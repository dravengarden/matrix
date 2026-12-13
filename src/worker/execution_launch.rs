//! The worker's execution endpoint for a session with an execution binding.
//!
//! An ordinary Provider reaches it through the loopback descriptor named by
//! `COWBOY_EXECUTION_DESCRIPTOR`. An account-sandboxed Provider's unit can
//! reach no host loopback service: its endpoint serves the Unix socket the
//! daemon binds into the unit, the daemon hands the unit the descriptor, and
//! the trusted process ledger admits every effect the unit has on the target
//! (docs/antigravity-real-accounts-design.md, R3-11 and "Revision 5
//! simplification").

use std::sync::Arc;

use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use tokio::sync::mpsc;

use super::{ManagedRound, WorkerArgs};
use crate::provider::{LaunchSpec, PreparedLaunch};
use crate::runtime_wire::StartSession;
use crate::worker_execution::{Client, Endpoint, LEDGER_ENV, Ledger};

pub(super) fn validate_automation_run_binding(
    args: &WorkerArgs,
) -> Result<Option<crate::execution_environment::AutomationRunV1>> {
    let automation_run = args
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.automation_run());
    if let Some(binding) = &args.execution_binding
        && binding
            .record()
            .get("phase")
            .and_then(serde_json::Value::as_str)
            == Some(crate::execution_environment::AUTOMATION_RUN_BINDING_PHASE)
        && automation_run.is_none()
    {
        anyhow::bail!("malformed automation_run execution binding");
    }
    if let Some(auto) = &automation_run {
        auto.validate().map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            auto.session_id == args.session_id && std::path::Path::new(&auto.cwd) == args.cwd,
            "automation run worker identity mismatch"
        );
        anyhow::ensure!(
            auto.provider_generation_digest == args.provider_generation_digest,
            "automation run worker Provider generation digest mismatch"
        );
    }
    Ok(automation_run)
}

pub(super) async fn prepare_provider(
    args: &WorkerArgs,
    automation_run: Option<&crate::execution_environment::AutomationRunV1>,
    managed_profile: Option<cowboy_provider_sdk::ManagedRuntimeProfile>,
) -> Result<(
    PreparedLaunch,
    Option<cowboy_provider_sdk::ProviderBehaviorContract>,
)> {
    use crate::provider;
    let delegation = args.delegation_launch.as_ref();
    Ok(if let Some(scope) = &args.launch_scope {
        anyhow::ensure!(
            scope.matches(args, &scope.backend_id),
            "worker argument mismatch"
        );
        let profile = if let Some(auto) = &automation_run {
            provider::LaunchProfile::Automation(auto.profile)
        } else if let Some(delegation) = delegation {
            provider::LaunchProfile::Delegation(delegation.profile)
        } else {
            managed_profile.map_or(
                provider::LaunchProfile::Ordinary,
                provider::LaunchProfile::Managed,
            )
        };
        let pair = crate::machine_protocol::account_scope::Scope {
            backend_id: scope.backend_id.clone(),
            custody: scope.custody,
        };
        let (launch, behavior) = provider::prepare_backend(&args.provider, profile, &pair).await?;
        (launch, Some(behavior))
    } else {
        let prepared = if let Some(auto) = &automation_run {
            provider::prepare_automation(&args.provider, auto.profile).await?
        } else if let Some(delegation) = delegation {
            provider::prepare_delegation(&args.provider, delegation.profile).await?
        } else {
            provider::prepare(&args.provider, managed_profile).await?
        };
        (prepared, None)
    })
}

pub(super) fn worker_launch_declaration(
    args: &WorkerArgs,
    provider_behavior: Option<cowboy_provider_sdk::ProviderBehaviorContract>,
    context_budget: Option<crate::deepseek_context::ContextBudget>,
    cache_protection: Option<bool>,
) -> crate::runtime_wire::StartSession {
    crate::runtime_wire::StartSession {
        account_scope: args.launch_scope.as_ref().map(|s| {
            crate::machine_protocol::account_scope::Scope {
                backend_id: s.backend_id.clone(),
                custody: s.custody,
            }
        }),
        agent_no: args.launch_scope.as_ref().map(|s| s.agent_no),
        session_id: args.session_id.clone(),
        provider: args.provider.clone(),
        provider_version: args.provider_version.clone(),
        provider_generation_digest: args.provider_generation_digest.clone(),
        provider_account_id: args.provider_account_id.clone(),
        provider_auth_generation: args.provider_auth_generation,
        provider_credential_auth_generation: args.provider_credential_auth_generation,
        provider_behavior,
        cwd: args.cwd.display().to_string(),
        agent_session_id: args.resume.clone(),
        system: args.system,
        context_window: context_budget.map(|value| value.context_window),
        auto_compact_token_limit: context_budget.map(|value| value.auto_compact_token_limit),
        cache_protection,
        generation: args.generation.clone(),
        fallback_for: args.fallback_for.clone(),
        adopt_only: false,
        execution_binding: args.execution_binding.clone(),
        extensions: None,
        mcp_plan: args.mcp_plan.clone(),
        native_fork: args.native_fork.clone().map(Box::new),
        subagent_policy: args.subagent_policy.clone(),
        swarm_policy: args.swarm_policy.clone().map(Box::new),
        workflow_agent_policy: args.workflow_agent_policy.clone().map(Box::new),
        delegation_launch: args.delegation_launch.clone(),
        // The hint is consumed during ACP startup. Do not redeclare old
        // preferences on behalf of a live worker after its config changes.
        initial_config_preferences: None,
    }
}

/// The signed profile owns the default arguments; only typed, admitted
/// Codex overrides may add these environment values to a delegated launch.
pub(super) fn apply_delegation_config(
    spec: &mut LaunchSpec,
    config: Option<&cowboy_provider_sdk::CodexDelegationConfig>,
) -> Result<()> {
    const MEMORY_RECALL: &str = "COWBOY_CODEX_DELEGATION_MEMORY_RECALL";
    const CONFIG_ARGS: &str = "COWBOY_CODEX_DELEGATION_CONFIG_ARGS";
    // Absence is the signed profile default. Never take either override from
    // an inherited worker environment, including an explicit recall opt-out.
    for name in [MEMORY_RECALL, CONFIG_ARGS] {
        spec.package_remove_env.insert(name.into());
        spec.env.remove(name);
    }
    let Some(config) = config else {
        return Ok(());
    };
    config.validate(crate::runtime_wire::delegation_goal::MAX_GOAL_TOKEN_BUDGET)?;
    if config.memory_recall == Some(true) {
        spec.env.insert(MEMORY_RECALL.into(), "1".into());
    }
    let extra = config.to_codex_config_args();
    if !extra.is_empty() {
        spec.env
            .insert(CONFIG_ARGS.into(), serde_json::to_string(&extra)?);
    }
    Ok(())
}

/// Select the exact signed alternate argument only for a finalized colocated
/// declaration. No ambient environment or missing descriptor can select it.
fn select_colocated_profile(args: &WorkerArgs, spec: &mut LaunchSpec) -> Result<bool> {
    use crate::execution_environment::{
        DIRECT_NATIVE_ARGUMENT, DIRECT_NATIVE_ARGUMENT_ENV, SPLIT_EXECUTION_ARGUMENT,
    };
    let alternate = spec.env.remove(DIRECT_NATIVE_ARGUMENT_ENV);
    spec.package_remove_env
        .insert(DIRECT_NATIVE_ARGUMENT_ENV.into());
    let Some(record) = args
        .execution_binding
        .as_ref()
        .filter(|binding| binding.is_colocated())
    else {
        return Ok(false);
    };
    let binding = record
        .colocated()
        .context("colocated_admission_unavailable")?;
    anyhow::ensure!(
        binding.accepts_launch(
            &args.provider,
            &args.session_id,
            &args.provider_account_id,
            &args.cwd.display().to_string()
        ) && !args.provider_generation_digest.is_empty()
            && !args.provider_version.is_empty()
            && args
                .provider_auth_generation
                .is_some_and(|generation| generation > 0)
            && !args.system
            && args.native_fork.is_none()
            && args.subagent_policy.is_none()
            && args.swarm_policy.is_none()
            && args.workflow_agent_policy.is_none(),
        "colocated_admission_unavailable"
    );
    let mut modes = spec
        .args
        .iter_mut()
        .filter(|arg| arg.starts_with("--cowboy-execution-mode"));
    let mode = modes
        .next()
        .context("Provider generation has no signed ordinary execution mode")?;
    anyhow::ensure!(
        mode.as_str() == SPLIT_EXECUTION_ARGUMENT
            && modes.next().is_none()
            && alternate.as_deref() == Some(DIRECT_NATIVE_ARGUMENT),
        "Provider generation has no signed direct-native launch profile"
    );
    *mode = alternate.expect("checked signed alternate");
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare(
    args: &WorkerArgs,
    launch: &StartSession,
    prepared: &PreparedLaunch,
    managed_child: bool,
    epoch: &str,
    notify_tx: &mpsc::UnboundedSender<()>,
    spec: &mut LaunchSpec,
) -> Result<(Option<Endpoint>, Option<ManagedRound>)> {
    if select_colocated_profile(args, spec)? {
        // The agent spawns in args.cwd (the attested workspace) and uses its
        // own tools. There is no remote executor, descriptor or process ledger.
        return Ok((None, None));
    }
    let Some(binding) = args
        .execution_binding
        .as_ref()
        .filter(|b| !managed_child && b.automation_run().is_none())
    else {
        return Ok((None, None));
    };
    anyhow::ensure!(
        prepared.execution_jsonrpc,
        "Provider generation does not support execution environments"
    );
    let binding = binding.decode().map_err(anyhow::Error::msg)?;
    let binding_profile = binding.managed.as_ref().map(|managed| managed.profile);
    anyhow::ensure!(
        launch
            .provider_behavior
            .as_ref()
            .and_then(|behavior| behavior.execution.as_ref())
            .is_some_and(|execution| execution.accepts(
                binding.environment.protocol,
                &binding.environment.executor_digest
            )),
        "Provider generation has not accepted this exact executor"
    );
    anyhow::ensure!(
        binding.runtime.cwd == args.cwd.display().to_string(),
        "execution runtime directory mismatch"
    );
    let client = Client::new(
        args.session_id.clone(),
        epoch.to_owned(),
        binding.clone(),
        notify_tx.clone(),
    );
    let active_policies = usize::from(args.subagent_policy.is_some())
        + usize::from(args.swarm_policy.is_some())
        + usize::from(args.workflow_agent_policy.is_some());
    anyhow::ensure!(
        active_policies <= 1,
        "execution launch cannot carry multiple child launch policies"
    );
    if let Some(policy) = args.subagent_policy.clone() {
        client.set_subagent_policy(policy);
    }
    if let Some(policy) = args.swarm_policy.clone() {
        policy.validate().map_err(anyhow::Error::msg)?;
        client.set_swarm_policy(policy);
    }
    if let Some(policy) = args.workflow_agent_policy.clone() {
        policy.validate().map_err(anyhow::Error::msg)?;
        client.set_workflow_agent_policy(policy);
    }
    let mut managed_round = None;
    if let Some(profile) = binding_profile {
        let (ready, receiver) = tokio::sync::watch::channel(None);
        let marker = Arc::new(Mutex::new(None));
        let (fetch, stored) = (Arc::clone(&client), Arc::clone(&marker));
        tokio::spawn(async move {
            let result = fetch.managed_round(profile).await.map(|round| {
                *stored.lock() = Some(round);
            });
            let _ =
                ready.send(Some(result.map_err(|error| {
                    format!("managed call round is unavailable: {error}")
                })));
        });
        managed_round = Some(ManagedRound {
            ready: receiver,
            marker,
        });
    }
    if args.provider == "antigravity" {
        let path = std::env::var_os(LEDGER_ENV)
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute());
        client.set_ledger(Ledger::open(&args.session_id, path)?);
        let summary = if client.subagent_allow_mcp() {
            // One read of the verified extension descriptor serves both what the
            // worker runs and what the proxy learns.
            // The frozen copy exists only when the launch carried an MCP plan.
            let frozen = args
                .mcp_plan
                .as_ref()
                .and_then(|_| spec.env.get("COWBOY_SESSION_EXTENSIONS").cloned());
            let descriptor = super::sandbox_extensions::load(frozen.as_deref());
            let extensions = super::sandbox_extensions::derive(
                descriptor.as_ref(),
                frozen.is_some(),
                &args.session_id,
            );
            let summary_val = wire_child_memory_policy(&client, extensions);
            Some(summary_val)
        } else {
            client.set_extensions(crate::worker_execution::ExtensionBroker::start(
                &client,
                crate::worker_execution::ExtensionPlan::default(),
                None,
            ));
            Some(serde_json::json!({
                "schema": 2,
                "session": args.session_id,
                "memory": null,
            }))
        };
        let managed_resume = binding_profile.and_then(|_| {
            args.resume
                .as_deref()
                .or(launch.agent_session_id.as_deref())
                .filter(|id| !id.trim().is_empty())
        });
        let endpoint =
            Endpoint::start_with_options(Arc::clone(&client), &args.cwd, summary, managed_resume)
                .await?;
        if let Some(descriptor) = endpoint.descriptor() {
            spec.env.insert(
                crate::worker_execution::DESCRIPTOR_ENV.to_owned(),
                descriptor.display().to_string(),
            );
        }
        return Ok((Some(endpoint), managed_round));
    }
    let endpoint = Endpoint::start(client, &args.cwd).await?;
    if let Some(descriptor) = endpoint.descriptor() {
        spec.env.insert(
            crate::worker_execution::DESCRIPTOR_ENV.to_owned(),
            descriptor.display().to_string(),
        );
    }
    Ok((Some(endpoint), managed_round))
}

/// Bound of the teardown settlement; what remains is left to the target
/// keeper's unattended reap.
const TEARDOWN_SETTLE: std::time::Duration = std::time::Duration::from_secs(60);

/// Fence every turn and terminate every recorded process at teardown.
pub(super) async fn settle(execution: Arc<Client>) {
    if execution.ledger().is_none() {
        return;
    }
    if tokio::time::timeout(TEARDOWN_SETTLE, execution.settle_all())
        .await
        .is_err()
    {
        let pending = execution.ledger().map_or(0, |ledger| ledger.live().len());
        tracing::warn!(
            event_name = signal_codes::SignalCode::CowboyExecutionLedgerPending.as_str(),
            pending,
            "target processes remain; the keeper's reap is the backstop"
        );
        if let Some(ledger) = execution.ledger() {
            ledger.mark_unresolved_effects_uncertain();
        }
    }
}

/// Surface the ledger's uncertain effect, durable across workers, in this
/// worker's snapshot.
pub(super) fn observe(shared: &Arc<super::Shared>) {
    let Some(client) = shared.execution.as_ref() else {
        return;
    };
    let weak_wake = Arc::downgrade(shared);
    client.relays().set_recording_wakeup(Box::new(move || {
        if let Some(shared) = weak_wake.upgrade() {
            let _ = shared.notify.send(());
        }
    }));
    let Some(ledger) = client.ledger() else {
        return;
    };
    if let Some(method) = ledger.uncertain_effect() {
        shared.snapshot.lock().uncertain_effect = Some(crate::runtime_wire::UncertainEffect {
            method,
            sequence: ledger.uncertain_sequence(),
        });
    }
    let weak = Arc::downgrade(shared);
    ledger.set_observer(Box::new(move |method, sequence| {
        if let Some(shared) = weak.upgrade() {
            let _pub_guard = shared.crashed_drain.enter_event_publisher(&shared);
            shared.mark_uncertain_effect(method, sequence);
        }
    }));
}

pub(super) fn observe_with_slot(
    shared: &Arc<super::Shared>,
    ledger_slot: Option<Arc<Mutex<Option<Arc<Ledger>>>>>,
) {
    observe(shared);
    if let (Some(slot), Some(ledger)) = (
        ledger_slot,
        shared
            .execution
            .as_ref()
            .and_then(|client| client.ledger())
            .cloned(),
    ) {
        *slot.lock() = Some(ledger);
    }
}

/// Fence new target effects, start full execution settlement in parallel with
/// ACP shutdown (whose relay drain can run up to 10s), cancel any active turn,
/// and arm a bounded settlement deadline without severing broker IPC.
pub(super) fn trigger_sigterm_settlement(
    shared: &Arc<super::Shared>,
    cmd_tx: &mut Option<mpsc::UnboundedSender<crate::acp::AgentCommand>>,
    shutdown_deadline: &mut Option<tokio::time::Instant>,
) {
    if shutdown_deadline.is_some() {
        return;
    }
    if let Some(execution) = shared.execution.clone() {
        tokio::spawn(async move {
            execution.settle_all().await;
        });
    }
    if let Some(tx) = cmd_tx.take() {
        let _ = tx.send(crate::acp::AgentCommand::Cancel);
    }
    *shutdown_deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(12));
}

pub(super) fn finalize_sigterm_cutoff(shared: &super::Shared) {
    if let Some(ledger) = shared.execution.as_ref().and_then(|client| client.ledger()) {
        ledger.mark_unresolved_effects_uncertain();
    }
}

/// Verify epoch, workspace identity, and (when negotiated via `Some(ack)`)
/// uncertainty sequence at command admission without overwriting an active
/// turn's ledger state before `prompt_lock` is acquired.
pub(super) fn check_prompt_admission(
    shared: &super::Shared,
    expected_worker_epoch: Option<&str>,
    acknowledged_uncertain_sequence: Option<u64>,
) -> std::result::Result<(), String> {
    if let Some(expected) = expected_worker_epoch
        && expected != shared.worker_epoch
    {
        return Err("worker epoch changed before prompt admission".to_owned());
    }
    if let Some(message) = shared.workspace_replaced() {
        return Err(message);
    }
    if let Some(acknowledged) = acknowledged_uncertain_sequence
        && let Some(snap) = shared.snapshot.lock().uncertain_effect.clone()
    {
        let required = snap.sequence.max(1);
        if required > acknowledged {
            return Err(format!(
                "Target {} outcome is uncertain (sequence {required}); review and acknowledge before continuing",
                snap.method
            ));
        }
    }
    if let Some(execution) = shared.execution.as_ref()
        && let Some(ledger) = execution.ledger()
    {
        ledger.check_uncertain(acknowledged_uncertain_sequence)?;
    }
    Ok(())
}

/// Atomically re-verify workspace identity and uncertainty sequence and open
/// `turn_id` in the execution ledger right when the prompt starts running.
pub(super) fn begin_prompt_turn(
    shared: &super::Shared,
    turn_id: &str,
    acknowledged_uncertain_sequence: Option<u64>,
) -> std::result::Result<(), String> {
    if let Some(message) = shared.workspace_replaced() {
        return Err(message);
    }
    if let Some(acknowledged) = acknowledged_uncertain_sequence
        && let Some(snap) = shared.snapshot.lock().uncertain_effect.clone()
    {
        let required = snap.sequence.max(1);
        if required > acknowledged {
            return Err(format!(
                "Target {} outcome is uncertain (sequence {required}); review and acknowledge before continuing",
                snap.method
            ));
        }
    }
    if let Some(execution) = shared.execution.as_ref()
        && let Some(ledger) = execution.ledger()
    {
        ledger.try_begin_turn(turn_id, acknowledged_uncertain_sequence)?;
        execution.reconcile_fenced_processes();
    }
    Ok(())
}

fn wire_child_memory_policy(
    client: &Arc<Client>,
    extensions: super::sandbox_extensions::SandboxExtensions,
) -> serde_json::Value {
    let is_child_worker = client.swarm_policy().is_some()
        || client.subagent_policy().is_some()
        || client.workflow_agent_policy().is_some();
    let allow_memory = client
        .swarm_policy()
        .is_none_or(|policy| policy.enable_mcp_tools)
        && client
            .workflow_agent_policy()
            .is_none_or(|policy| policy.enable_mcp_tools);
    let mut memory_bridge = if allow_memory {
        extensions.memory
    } else {
        None
    };
    if is_child_worker && let Some(memory) = &mut memory_bridge {
        memory.disable_observe();
    }
    if let Some(memory) = &memory_bridge {
        client.set_memory(memory.clone());
    }
    let mut summary_val = extensions.summary;
    if !allow_memory && let Some(obj) = summary_val.as_object_mut() {
        obj.insert("memory".to_owned(), serde_json::Value::Null);
    } else if is_child_worker
        && let Some(mem_obj) = summary_val
            .get_mut("memory")
            .and_then(serde_json::Value::as_object_mut)
    {
        mem_obj.insert("observe".to_owned(), serde_json::Value::Bool(false));
    }
    client.set_extensions(crate::worker_execution::ExtensionBroker::start(
        client,
        extensions.plan,
        memory_bridge,
    ));
    summary_val
}

impl super::Shared {
    /// Open or close the execution ledger's readiness window: the
    /// projection's readiness probe runs only while this worker is starting
    /// its session, an authorization from worker state, never from the
    /// caller's process id.
    pub(super) fn readiness_window(&self, starting: bool) {
        if let Some(ledger) = self.execution.as_ref().and_then(|client| client.ledger()) {
            ledger.set_readiness(starting);
        }
    }
}

#[cfg(test)]
pub(super) fn colocated_worker_args(
    mode: crate::execution_environment::ColocatedWorkspaceMode,
) -> WorkerArgs {
    let pending: crate::execution_environment::ColocatedPendingV1 =
        serde_json::from_value(serde_json::json!({
            "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prepare",
            "session_id": "s", "machine_id": "hawk", "workspace_id": "repo",
            "source_path": "/source/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
        }))
        .unwrap();
    let binding = pending
        .finalize_with_mode(
            crate::execution_environment::WorkspaceLocation {
                id: "repo".into(),
                worktree_id: "s".into(),
                source_path: "/source/repo".into(),
                cwd: if mode.is_worktree() {
                    "/worktrees/s"
                } else {
                    "/source/repo"
                }
                .into(),
            },
            "incarnation".into(),
            mode,
        )
        .unwrap();
    WorkerArgs {
        launch_scope: None,
        session_id: "s".into(),
        provider: "antigravity".into(),
        provider_version: "1.0.0".into(),
        provider_generation_digest: "signed".into(),
        provider_auth_generation: Some(1),
        provider_credential_auth_generation: None,
        provider_account_id: pending.account_id,
        cwd: binding.workspace.cwd.clone().into(),
        socket: "/run/test".into(),
        resume: None,
        native_fork: None,
        system: false,
        generation: "worker".into(),
        worker_epoch: None,
        fallback_for: None,
        execution_binding: Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(&binding).unwrap(),
        )),
        mcp_plan: None,
        subagent_policy: None,
        swarm_policy: None,
        workflow_agent_policy: None,
        delegation_launch: None,
        initial_config_preferences: None,
    }
}

#[cfg(test)]
mod colocated_tests {
    use super::*;
    use crate::execution_environment::{
        ColocatedWorkspaceMode, DIRECT_NATIVE_ARGUMENT, DIRECT_NATIVE_ARGUMENT_ENV,
        SPLIT_EXECUTION_ARGUMENT,
    };
    use crate::provider::remote_generation;

    fn signed_spec() -> LaunchSpec {
        let mut spec = remote_generation("antigravity").unwrap();
        spec.args = vec![
            "acp".into(),
            SPLIT_EXECUTION_ARGUMENT.into(),
            "--disable-telemetry".into(),
        ];
        spec.env.insert(
            DIRECT_NATIVE_ARGUMENT_ENV.into(),
            DIRECT_NATIVE_ARGUMENT.into(),
        );
        spec
    }

    #[test]
    fn colocated_profile_is_selected_from_signed_arguments_only() {
        assert_colocated_profile(ColocatedWorkspaceMode::Worktree);
    }

    #[test]
    fn colocated_in_place_profile_requires_the_same_signed_admission() {
        assert_colocated_profile(ColocatedWorkspaceMode::InPlaceNonGit);
    }

    #[test]
    fn colocated_delegation_preserves_executor_profile_when_selecting_direct_native() {
        let mut args = colocated_worker_args(ColocatedWorkspaceMode::Worktree);
        args.delegation_launch = Some(crate::runtime_wire::DelegationLaunchSpec {
            profile: cowboy_provider_sdk::DelegationRuntimeProfile::ExecutorV1,
            codex: None,
        });
        let mut split = signed_spec();
        split
            .args
            .push("--cowboy-delegation-profile=executor-v1".into());
        let mut colocated = split.clone();
        assert!(select_colocated_profile(&args, &mut colocated).unwrap());
        assert_eq!(
            colocated.args,
            [
                "acp",
                DIRECT_NATIVE_ARGUMENT,
                "--disable-telemetry",
                "--cowboy-delegation-profile=executor-v1"
            ]
        );
        assert!(!colocated.env.contains_key(DIRECT_NATIVE_ARGUMENT_ENV));
        args.execution_binding = Some(crate::execution_environment::fixture());
        assert!(!select_colocated_profile(&args, &mut split).unwrap());
        assert_eq!(
            split.args,
            [
                "acp",
                SPLIT_EXECUTION_ARGUMENT,
                "--disable-telemetry",
                "--cowboy-delegation-profile=executor-v1"
            ]
        );
    }

    fn assert_colocated_profile(mode: ColocatedWorkspaceMode) {
        let mut args = colocated_worker_args(mode);
        args.mcp_plan = Some(Box::new(crate::mcp_binding::NativeLaunchPlan {
            schema: 1,
            command: "/local/bin/cowboy".into(),
            bindings: vec![crate::mcp_binding::NativeLaunchBinding {
                name: "suger".into(),
                descriptor: "/private/suger.json".into(),
            }],
        }));
        let mut spec = signed_spec();
        assert!(select_colocated_profile(&args, &mut spec).unwrap());
        assert_eq!(
            spec.args,
            ["acp", DIRECT_NATIVE_ARGUMENT, "--disable-telemetry"]
        );
        assert!(!spec.env.contains_key(DIRECT_NATIVE_ARGUMENT_ENV));
        let mut old = signed_spec();
        old.env.clear();
        assert!(select_colocated_profile(&args, &mut old).is_err());
        let mut duplicated = signed_spec();
        duplicated.args.push(SPLIT_EXECUTION_ARGUMENT.into());
        assert!(select_colocated_profile(&args, &mut duplicated).is_err());
        args.system = true;
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.system = false;
        args.native_fork = Some(crate::runtime_wire::NativeFork {
            agent_session_id: "native-parent".into(),
            message_id: None,
        });
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.native_fork = None;
        args.subagent_policy = Some(crate::runtime_wire::SubagentLaunchPolicy {
            parent_session_id: "parent".into(),
            enable_write_tools: true,
            enable_mcp_tools: true,
        });
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.subagent_policy = None;
        let account = std::mem::take(&mut args.provider_account_id);
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.provider_account_id = account;
        args.provider = "codex".into();
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.provider = "antigravity".into();
        args.session_id = "other".into();
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.session_id = "s".into();
        args.provider_auth_generation = Some(0);
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.provider_auth_generation = Some(1);
        let cwd = args.cwd.clone();
        args.cwd = if mode.is_worktree() {
            "/source/repo"
        } else {
            "/worktrees/s"
        }
        .into();
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.cwd = cwd;

        let binding = args
            .execution_binding
            .as_ref()
            .unwrap()
            .colocated()
            .unwrap();
        let mut malformed = serde_json::to_value(&binding).unwrap();
        malformed["mode"] = serde_json::json!(if mode.is_worktree() {
            "in_place_non_git"
        } else {
            "worktree"
        });
        args.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            malformed,
        ));
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());
        args.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(binding.pending).unwrap(),
        ));
        assert!(select_colocated_profile(&args, &mut signed_spec()).is_err());

        args.execution_binding = None;
        for mode in [
            SPLIT_EXECUTION_ARGUMENT,
            "--cowboy-execution-mode=managed-read-only",
        ] {
            let mut spec = signed_spec();
            spec.args[1] = mode.into();
            assert!(!select_colocated_profile(&args, &mut spec).unwrap());
            assert_eq!(spec.args[1], mode);
        }
    }
}
