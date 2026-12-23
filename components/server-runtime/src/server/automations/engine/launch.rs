//! Automation run execution, Machine Protocol 60 preparation, atomic session
//! binding, single-use prompt dispatch, turn observation, and settlement
//! (`docs/automations.md` §5.2–§5.4).

use std::collections::BTreeMap;
use std::sync::Arc;

use agent_client_protocol::v1::schema::ContentBlock;
use cowboy_provider_sdk::AutomationRuntimeProfile;
use futures::future::BoxFuture;

use super::super::super::{AppState, ResolvedProviderGeneration};
use super::super::ledger::Ledger;
use super::super::{ServicePolicy, auth, check_trusted_unattended_placement, now_ms};
use super::observe::observe_bound_run;
use super::quota::{QuotaGate, bounded_defer_backoff_ms, evaluate_quota_gate};
use super::start::{LaunchIds, end_unreported_worker, wait_for_turn};
use super::{next_slot_after_completion, settle_failed};
use crate::acp::AgentCommand;
use crate::automations::spec::{AutomationSpecV1, ExecutionProfile, WorkspaceMode};
use crate::automations::{parse_duration_ms, sha256_prefixed};
use crate::core::{AutomationDispatchToken, Hub, SessionOrigin, SessionRegistration};
use crate::execution_environment::{
    AUTOMATION_RUN_BINDING_PHASE, AutomationRunV1, ExecutionBinding,
};
use crate::machine_protocol::AUTOMATION_EXECUTION_PROTOCOL_VERSION;
use crate::machine_protocol::execution::{
    Action as ExecAction, AutomationPreflightOutcomeV1, AutomationPreparedV1,
    AutomationRunPrepareV1, Request as ExecRequest, Response as ExecResponse,
};
use crate::provider_account::ProviderAccountId;
use crate::server::provider_accounts::controls::RunTurn;
use crate::store::automations::{
    AutomationRecord, AutomationRevisionRecord, AutomationRunRecord, AutomationState,
    BindRunLaunchInput, RunState, SettleRunInput, StateDisposition, TriggerSource,
};

const MACHINE_OFFLINE_DEFER_WINDOW_MS: i64 = 30 * 60_000;

/// RAII guard ensuring `Coordinator::in_flight_runs` releases on every return path.
pub(super) struct ObserverGuard {
    state: Arc<AppState>,
    run_id: String,
}

impl ObserverGuard {
    pub(super) fn acquire(state: &Arc<AppState>, run_id: &str) -> Option<Self> {
        state.automations.try_claim_observer(run_id).then(|| Self {
            state: Arc::clone(state),
            run_id: run_id.to_owned(),
        })
    }
}

impl Drop for ObserverGuard {
    fn drop(&mut self) {
        self.state.automations.release_observer(&self.run_id);
    }
}

/// Execute a run already claimed into `PreflightRunning` by the scheduler loop.
pub(super) async fn execute_claimed_run(
    state: Arc<AppState>,
    store: Ledger,
    run: AutomationRunRecord,
    guard: ObserverGuard,
) {
    let policy = ServicePolicy::from_state(&state);
    let now = now_ms();

    let (automation, revision, spec) =
        match revalidate_handoff(&state, &store, &run, policy, now).await {
            Ok(loaded) => loaded,
            Err(HandoffBlock::Cancelled(code)) => {
                let _ = super::settle_cancelled(
                    &state,
                    &store,
                    &run,
                    None,
                    policy.max_consecutive_failures,
                    code,
                    StateDisposition::NeverStaged,
                    None,
                    now,
                )
                .await;
                return;
            }
            Err(HandoffBlock::Failed { spec, code, detail }) => {
                let _ = settle_failed(
                    &state,
                    &store,
                    &run,
                    spec.as_deref(),
                    policy.max_consecutive_failures,
                    code,
                    &detail,
                    StateDisposition::NeverStaged,
                    None,
                    now,
                )
                .await;
                return;
            }
        };

    let runtime_profile = runtime_profile_for(spec.agent.execution_profile);
    let Some(generation) = resolve_provider_and_quota(
        &state,
        &store,
        &run,
        &revision,
        &spec,
        runtime_profile,
        policy,
        now,
    )
    .await
    else {
        return;
    };

    let ids = LaunchIds::new(&state, &run);

    let prepared = match prepare_on_execution_machine(
        &state,
        &automation,
        &revision,
        &spec,
        &run,
        &ids.session_id,
        runtime_profile,
        &generation.digest,
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(PrepareBlock::Defer(reason)) => {
            defer_run(
                &state,
                &store,
                &run,
                &spec,
                RunState::DeferredCapacity,
                reason,
                now,
            )
            .await;
            return;
        }
        Err(PrepareBlock::Fail { code, detail }) => {
            let _ = settle_failed(
                &state,
                &store,
                &run,
                Some(&spec),
                policy.max_consecutive_failures,
                code,
                &detail,
                StateDisposition::NeverStaged,
                None,
                now,
            )
            .await;
            return;
        }
    };

    if !should_proceed_after_preflight(&state, &store, &revision, &spec, &run, &prepared, policy)
        .await
    {
        return;
    }

    let Some(turn) = wait_for_turn(&state, &store, &run, &revision).await else {
        // The scheduler stops what the Machine prepared.
        state.automations.wake();
        return;
    };

    // The prompt is an effect: it waits its turn behind other prompts and is
    // sent at most once. What it needs stays in memory only, so a restart
    // never sends it later.
    let id = run.id.clone();
    let launch = Launch {
        store: store.clone(),
        automation,
        revision,
        spec,
        run,
        generation,
        prepared,
        runtime_profile,
        ids,
        guard,
        turn,
    };
    let sender = Arc::clone(&state);
    let start: Start = Box::new(move || Box::pin(launch.start(sender)));
    state.automations.launches.lock().insert(id.clone(), start);
    let asked = store.start_automation_run(&id, now_ms()).await;
    if !matches!(asked, Ok(true)) {
        if let Err(error) = asked {
            tracing::warn!(%error, run = %id, "automation start could not be recorded");
        }
        state.automations.launches.lock().remove(&id);
        state.automations.wake();
    }
}

/// Send the prompt of a prepared run, or say why it was not sent.
pub(in crate::server::automations) type Start =
    Box<dyn FnOnce() -> BoxFuture<'static, Result<(), &'static str>> + Send>;

/// A prepared run that waits to send its prompt. While it exists, its guard
/// keeps the scheduler from taking the run for an orphan.
struct Launch {
    store: Ledger,
    automation: AutomationRecord,
    revision: AutomationRevisionRecord,
    spec: AutomationSpecV1,
    run: AutomationRunRecord,
    generation: ResolvedProviderGeneration,
    prepared: AutomationPreparedV1,
    runtime_profile: AutomationRuntimeProfile,
    ids: LaunchIds,
    guard: ObserverGuard,
    /// Kept until the prompt is handed over.
    turn: Option<RunTurn>,
}

/// The Machine need not keep what it prepared. It drops that by itself too.
async fn discard_checkpoint(state: &AppState, run: &AutomationRunRecord, base: i64) {
    let machine = &run.execution_machine_id;
    let _ =
        commit_machine_checkpoint(state, machine, &run.automation_id, &run.id, base, false).await;
}

#[allow(clippy::too_many_arguments)]
async fn resolve_provider_and_quota(
    state: &AppState,
    store: &Ledger,
    run: &AutomationRunRecord,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    runtime_profile: AutomationRuntimeProfile,
    policy: ServicePolicy,
    now: i64,
) -> Option<ResolvedProviderGeneration> {
    let generation =
        match resolve_signed_provider(state, store, run, revision, runtime_profile).await {
            Ok(resolved) => resolved,
            Err(ProviderBlock::Defer(reason)) => {
                defer_run(
                    state,
                    store,
                    run,
                    spec,
                    RunState::DeferredCapacity,
                    reason,
                    now,
                )
                .await;
                return None;
            }
            Err(ProviderBlock::Fail { code, detail }) => {
                let _ = settle_failed(
                    state,
                    store,
                    run,
                    Some(spec),
                    policy.max_consecutive_failures,
                    code,
                    &detail,
                    StateDisposition::NeverStaged,
                    None,
                    now,
                )
                .await;
                return None;
            }
        };
    match evaluate_quota_gate(
        state,
        spec,
        revision,
        Some((generation.version.as_str(), generation.digest.as_str())),
        now,
    )
    .await
    {
        QuotaGate::Allow => Some(generation),
        QuotaGate::Defer { reason } => {
            defer_run(
                state,
                store,
                run,
                spec,
                RunState::DeferredQuota,
                reason,
                now,
            )
            .await;
            None
        }
        QuotaGate::Fail { code } => {
            let _ = settle_failed(
                state,
                store,
                run,
                Some(spec),
                policy.max_consecutive_failures,
                code,
                "Quota policy rejected stale observation",
                StateDisposition::NeverStaged,
                None,
                now,
            )
            .await;
            None
        }
    }
}

async fn should_proceed_after_preflight(
    state: &AppState,
    store: &Ledger,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    run: &AutomationRunRecord,
    prepared: &AutomationPreparedV1,
    policy: ServicePolicy,
) -> bool {
    match &prepared.preflight {
        AutomationPreflightOutcomeV1::Quiet { summary } => {
            settle_preflight_quiet(
                state,
                store,
                revision,
                spec,
                run,
                prepared,
                summary.as_deref(),
                policy,
            )
            .await;
            false
        }
        AutomationPreflightOutcomeV1::Failed { code, detail } => {
            discard_and_fail(
                state,
                store,
                revision,
                spec,
                run,
                prepared.base_state_version,
                policy,
                code,
                detail,
            )
            .await;
            false
        }
        AutomationPreflightOutcomeV1::Skipped | AutomationPreflightOutcomeV1::Proceed { .. } => {
            true
        }
    }
}

enum HandoffBlock {
    Cancelled(&'static str),
    Failed {
        spec: Option<Box<AutomationSpecV1>>,
        code: &'static str,
        detail: String,
    },
}

async fn revalidate_handoff(
    state: &AppState,
    store: &Ledger,
    run: &AutomationRunRecord,
    policy: ServicePolicy,
    _now: i64,
) -> Result<(AutomationRecord, AutomationRevisionRecord, AutomationSpecV1), HandoffBlock> {
    if !policy.enabled {
        return Err(HandoffBlock::Cancelled("automations_disabled"));
    }
    let automation = store
        .get_automation_by_id(&run.automation_id)
        .await
        .ok()
        .flatten()
        .ok_or(HandoffBlock::Cancelled("automation_missing"))?;
    if automation.pause_epoch != run.pause_epoch
        || automation.state != AutomationState::Active
        || automation.circuit_open_latched
    {
        return Err(HandoffBlock::Cancelled("paused_before_start"));
    }
    if automation.active_revision_id.as_deref() != Some(run.revision_id.as_str()) {
        return Err(HandoffBlock::Cancelled("revision_superseded_before_start"));
    }
    let revision = store
        .executable_automation_revision(&run.revision_id)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| HandoffBlock::Failed {
            spec: None,
            code: "revision_missing",
            detail: "Active revision missing".to_owned(),
        })?;
    if !state
        .supervisor
        .runtime_allowed(&revision.provider_id, &run.runtime_machine_id)
        || revision.owner_user_id != run.owner_user_id
        || revision.automation_id != run.automation_id
        || revision.runtime_machine_id != run.runtime_machine_id
        || revision.execution_machine_id != run.execution_machine_id
        || revision.provider_account_id.as_deref().unwrap_or("") != run.provider_account_id
    {
        return Err(HandoffBlock::Cancelled("automation_binding_refused"));
    }
    let spec: AutomationSpecV1 =
        serde_json::from_str(&revision.canonical_config_json).map_err(|_| {
            HandoffBlock::Failed {
                spec: None,
                code: "invalid_revision_spec",
                detail: "Stored spec could not be decoded".to_owned(),
            }
        })?;
    let diags = spec.validate(policy.validation_policy());
    if !diags.is_empty() {
        return Err(HandoffBlock::Failed {
            spec: Some(Box::new(spec)),
            code: "policy_matrix_rejected",
            detail: format!("Revision no longer passes live policy: {}", diags[0].code),
        });
    }
    if let Err((code, detail)) = super::super::validate_phase_1a_placement(
        &revision.execution_machine_id,
        &revision.runtime_machine_id,
    ) {
        return Err(HandoffBlock::Failed {
            spec: Some(Box::new(spec)),
            code,
            detail,
        });
    }
    if let Err(code) = auth::reauthorize_owner(
        state,
        &run.owner_user_id,
        revision.provider_account_id.as_deref(),
    )
    .await
    {
        return Err(HandoffBlock::Failed {
            spec: Some(Box::new(spec)),
            code,
            detail: "Owner reauthorization failed".to_owned(),
        });
    }
    if spec.agent.execution_profile == ExecutionProfile::TrustedUnattended
        && let Err(code) = check_trusted_unattended_placement(
            state,
            &revision.execution_machine_id,
            &revision.runtime_machine_id,
        )
    {
        return Err(HandoffBlock::Failed {
            spec: Some(Box::new(spec)),
            code,
            detail: "Colocated trusted_unattended refused by host policy".to_owned(),
        });
    }
    if let Err(code) = verify_machine_fingerprints_strict(state, &revision).await {
        return Err(HandoffBlock::Failed {
            spec: Some(Box::new(spec)),
            code,
            detail:
                "Machine enrollment fingerprint verification failed; human re-approval required"
                    .to_owned(),
        });
    }
    if spec.target.workspace.mode != WorkspaceMode::ContextOnly
        && let Err((code, detail)) = verify_live_workspace_enrollment(store, &revision).await
    {
        return Err(HandoffBlock::Failed {
            spec: Some(Box::new(spec)),
            code,
            detail,
        });
    }
    Ok((automation, revision, spec))
}

async fn verify_machine_fingerprints_strict(
    state: &AppState,
    revision: &AutomationRevisionRecord,
) -> Result<(), &'static str> {
    if revision.execution_machine_fingerprint.trim().is_empty() {
        return Err("execution_machine_fingerprint_missing");
    }
    let exec_fp = auth::machine_fingerprint(state, &revision.execution_machine_id).await?;
    if exec_fp != revision.execution_machine_fingerprint {
        return Err("execution_machine_fingerprint_changed");
    }
    if revision.runtime_machine_fingerprint.trim().is_empty() {
        return Err("runtime_machine_fingerprint_missing");
    }
    let runtime_fp = auth::machine_fingerprint(state, &revision.runtime_machine_id).await?;
    if runtime_fp != revision.runtime_machine_fingerprint {
        return Err("runtime_machine_fingerprint_changed");
    }
    Ok(())
}

async fn verify_live_workspace_enrollment(
    store: &Ledger,
    revision: &AutomationRevisionRecord,
) -> Result<(), (&'static str, String)> {
    let machines = store
        .list_machines()
        .await
        .map_err(|e| ("store_unavailable", e.to_string()))?;
    let exec_machine = machines
        .into_iter()
        .find(|m| m.id == revision.execution_machine_id && !m.revoked)
        .ok_or_else(|| {
            (
                "machine_not_enrolled",
                format!(
                    "Execution Machine `{}` is not enrolled",
                    revision.execution_machine_id
                ),
            )
        })?;
    let workspaces: Vec<crate::machine_protocol::MachineWorkspace> = exec_machine
        .inventory
        .get("workspaces")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let enrolled = workspaces.iter().any(|w| {
        w.id == revision.workspace_id && w.canonical_path == revision.workspace_canonical_path
    });
    if !enrolled {
        return Err((
            "workspace_not_enrolled",
            format!(
                "Workspace `{}` is no longer enrolled at approved path on Machine `{}`",
                revision.workspace_id, revision.execution_machine_id
            ),
        ));
    }
    Ok(())
}

/// Unattended runs are agent-initiated even though the owner approved the
/// definition: refuse a `deny` Account before any session, worker or
/// credential exists.
pub(crate) async fn admit_account(
    state: &AppState,
    owner: &str,
    provider: &str,
    account: &ProviderAccountId,
) -> Result<(), ProviderBlock> {
    crate::server::agents::agent_initiated_allowed(
        &state.accounts,
        owner,
        provider,
        account,
        crate::server::agents::CallerKind::AgentInitiated,
    )
    .await
    .map_err(|refusal| ProviderBlock::Fail {
        code: refusal.code,
        detail: refusal.message(),
    })
}

pub(crate) enum ProviderBlock {
    Defer(&'static str),
    Fail { code: &'static str, detail: String },
}

async fn resolve_signed_provider(
    state: &AppState,
    store: &Ledger,
    run: &AutomationRunRecord,
    revision: &AutomationRevisionRecord,
    profile: AutomationRuntimeProfile,
) -> Result<ResolvedProviderGeneration, ProviderBlock> {
    if !state.runtime_router.connected(&revision.runtime_machine_id) {
        return Err(ProviderBlock::Defer("runtime_machine_offline"));
    }
    if !state
        .supervisor
        .runtime_allowed(&revision.provider_id, &revision.runtime_machine_id)
    {
        return Err(ProviderBlock::Fail {
            code: "runtime_policy",
            detail: format!(
                "Host policy forbids running Provider `{}` on Machine `{}`",
                revision.provider_id, revision.runtime_machine_id
            ),
        });
    }
    let machines = store
        .list_machines()
        .await
        .map_err(|e| ProviderBlock::Fail {
            code: "store_unavailable",
            detail: e.to_string(),
        })?;
    let runtime_machine = machines
        .iter()
        .find(|m| m.id == revision.runtime_machine_id && !m.revoked)
        .ok_or_else(|| ProviderBlock::Fail {
            code: "machine_not_enrolled",
            detail: format!(
                "Runtime Machine `{}` not enrolled",
                revision.runtime_machine_id
            ),
        })?;
    let inventory = crate::server::execution::sessions::providers(runtime_machine);
    let account = match revision
        .provider_account_id
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            ProviderAccountId::try_from(raw.to_owned()).map_err(|_| ProviderBlock::Fail {
                code: "pinned_provider_account_unavailable",
                detail: format!("Invalid provider account ID `{raw}`"),
            })?
        }
        None => crate::server::provider_accounts::resolve_for_create(
            &state.accounts,
            &run.owner_user_id,
            &revision.provider_id,
            None,
        )
        .await
        .map_err(|code| ProviderBlock::Fail {
            code,
            detail: format!("Provider account resolution failed ({code})"),
        })?,
    };
    admit_account(state, &run.owner_user_id, &revision.provider_id, &account).await?;
    let resolved = if !account.is_default() {
        crate::server::provider_accounts::registration::generation(
            &state.accounts,
            &inventory,
            &revision.provider_id,
            &run.owner_user_id,
            &account,
            &revision.runtime_machine_id,
        )
        .await
    } else {
        crate::server::resolve_provider_generation(
            &state.provider_catalog,
            &state.plugin_catalog,
            &inventory,
            &revision.provider_id,
            state.provider_auth.status(&revision.provider_id).as_ref(),
        )
    }
    .map_err(|detail| ProviderBlock::Fail {
        code: "provider_generation_unavailable",
        detail,
    })?;

    let package = state
        .provider_catalog
        .package(&revision.provider_id, &resolved.version, &resolved.digest)
        .ok_or_else(|| ProviderBlock::Fail {
            code: "provider_package_missing",
            detail: format!(
                "Signed Provider package `{}` {} ({}) is missing from catalog",
                revision.provider_id, resolved.version, resolved.digest
            ),
        })?;
    package
        .manifest
        .runtime
        .automation_launch_arguments(profile)
        .map_err(|err| ProviderBlock::Fail {
            code: "unsupported_automation_profile",
            detail: format!(
                "Signed Provider `{}` does not declare automation profile `{}`: {err}",
                revision.provider_id,
                profile.as_str()
            ),
        })?;
    Ok(resolved)
}

enum PrepareBlock {
    Defer(&'static str),
    Fail { code: &'static str, detail: String },
}

async fn still_executable(state: &AppState, revision: &AutomationRevisionRecord) -> bool {
    let Some(store) = state.automations.ledger() else {
        return false;
    };
    match store.executable_automation_revision(&revision.id).await {
        Ok(Some(current)) => {
            current.definition_digest == revision.definition_digest
                && state
                    .supervisor
                    .runtime_allowed(&current.provider_id, &current.runtime_machine_id)
        }
        Ok(None) => false,
        Err(error) => {
            tracing::warn!(%error,"automation handoff refused");
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn prepare_on_execution_machine(
    state: &AppState,
    automation: &AutomationRecord,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    run: &AutomationRunRecord,
    session_id: &str,
    runtime_profile: AutomationRuntimeProfile,
    provider_generation_digest: &str,
) -> Result<AutomationPreparedV1, PrepareBlock> {
    if !still_executable(state, revision).await {
        return Err(PrepareBlock::Defer("automation_binding_refused"));
    }
    let Some((_, protocol)) = state
        .machine_control
        .connection_protocol(&revision.execution_machine_id)
    else {
        return Err(PrepareBlock::Defer("execution_machine_offline"));
    };
    if protocol < AUTOMATION_EXECUTION_PROTOCOL_VERSION {
        return Err(PrepareBlock::Fail {
            code: "machine_protocol_unsupported",
            detail: format!(
                "Execution Machine `{}` speaks protocol {protocol}, but Automations require >= {AUTOMATION_EXECUTION_PROTOCOL_VERSION}",
                revision.execution_machine_id
            ),
        });
    }
    let context_files: BTreeMap<String, String> =
        serde_json::from_str(&revision.context_files_json).map_err(|e| PrepareBlock::Fail {
            code: "invalid_context_files",
            detail: format!("Stored context files corrupted: {e}"),
        })?;
    let (workspace_id, cwd) = match spec.target.workspace.mode {
        WorkspaceMode::ContextOnly => (None, "/".to_owned()),
        WorkspaceMode::ProjectCheckout => {
            if revision.workspace_id.is_empty() || revision.workspace_canonical_path.is_empty() {
                return Err(PrepareBlock::Fail {
                    code: "workspace_not_enrolled",
                    detail: "project_checkout automation requires an enrolled workspace".to_owned(),
                });
            }
            (
                Some(revision.workspace_id.clone()),
                revision.workspace_canonical_path.clone(),
            )
        }
        WorkspaceMode::ReadOnlySnapshot | WorkspaceMode::IsolatedWorktree => {
            return Err(PrepareBlock::Fail {
                code: "workspace_mode_unavailable_in_phase_1a",
                detail: format!(
                    "Workspace mode `{:?}` requires Machine snapshot/worktree materialization (deferred past Phase 1A)",
                    spec.target.workspace.mode
                ),
            });
        }
    };
    let binding = AutomationRunV1 {
        schema: 1,
        phase: AUTOMATION_RUN_BINDING_PHASE.to_owned(),
        automation_id: automation.id.clone(),
        run_id: run.id.clone(),
        revision_id: revision.id.clone(),
        session_id: session_id.to_owned(),
        execution_machine_id: revision.execution_machine_id.clone(),
        runtime_machine_id: revision.runtime_machine_id.clone(),
        workspace_id,
        workspace_incarnation_id: cowboy::model::short_id::mint_m("winc"),
        cwd,
        profile: runtime_profile,
        provider_generation_digest: provider_generation_digest.to_owned(),
        target_executor_digest: revision.context_tree_digest.clone(),
    };
    let preflight = spec.preflight.as_ref().filter(|p| p.enabled);
    let preflight_timeout_ms = preflight
        .and_then(|p| parse_duration_ms(&p.timeout).ok())
        .and_then(|ms| u64::try_from(ms).ok())
        .unwrap_or(60_000)
        .clamp(1_000, 300_000);
    let prepare_spec = AutomationRunPrepareV1 {
        binding,
        context_tree_digest: revision.context_tree_digest.clone(),
        context_files,
        base_state_version: run.base_state_version,
        preflight_enabled: preflight.is_some(),
        preflight_runtime: preflight.map(|p| p.runtime.clone()),
        preflight_script: preflight.map(|p| p.script.clone()),
        preflight_args: preflight.map(|p| p.args.clone()).unwrap_or_default(),
        preflight_timeout_ms,
        preflight_quiet_exit_code: preflight.map_or(10, |p| p.quiet_exit_code),
    };
    let resp = state
        .machine_control
        .execution_request(
            &revision.execution_machine_id,
            ExecRequest {
                service_id: state.service_id.clone(),
                machine_id: revision.execution_machine_id.clone(),
                action: ExecAction::PrepareAutomationRun {
                    spec: Box::new(prepare_spec),
                },
            },
        )
        .await
        .map_err(|err| PrepareBlock::Fail {
            code: "machine_prepare_failed",
            detail: err,
        })?;
    match resp {
        ExecResponse::AutomationPrepared { prepared } => Ok(prepared),
        ExecResponse::AutomationRefused { code } => Err(PrepareBlock::Fail {
            code: "machine_automation_refused",
            detail: format!("Execution Machine refused automation preparation: {code}"),
        }),
        ExecResponse::Refused { reason } => Err(PrepareBlock::Fail {
            code: "machine_execution_refused",
            detail: format!("Execution Machine refused request: {reason:?}"),
        }),
        other => Err(PrepareBlock::Fail {
            code: "unexpected_machine_response",
            detail: format!("Unexpected Machine response to PrepareAutomationRun: {other:?}"),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
async fn persist_and_bind_run_session(
    state: &Arc<AppState>,
    store: &Ledger,
    automation: &AutomationRecord,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    run: &AutomationRunRecord,
    generation: &ResolvedProviderGeneration,
    prepared: &AutomationPreparedV1,
    runtime_profile: AutomationRuntimeProfile,
    ids: &LaunchIds,
    policy: ServicePolicy,
) -> Option<crate::core::SessionMeta> {
    if !still_executable(state, revision).await {
        return None;
    }
    let exec_binding = AutomationRunV1 {
        schema: 1,
        phase: AUTOMATION_RUN_BINDING_PHASE.to_owned(),
        automation_id: automation.id.clone(),
        run_id: run.id.clone(),
        revision_id: revision.id.clone(),
        session_id: ids.session_id.clone(),
        execution_machine_id: revision.execution_machine_id.clone(),
        runtime_machine_id: revision.runtime_machine_id.clone(),
        workspace_id: (!revision.workspace_id.is_empty()).then(|| revision.workspace_id.clone()),
        workspace_incarnation_id: prepared.workspace_incarnation_id.clone(),
        cwd: prepared.cwd.clone(),
        profile: runtime_profile,
        provider_generation_digest: generation.digest.clone(),
        target_executor_digest: prepared.target_executor_digest.clone(),
    };
    let execution_binding = match serde_json::to_value(&exec_binding) {
        Ok(val) => Some(ExecutionBinding::from_record(val)),
        Err(err) => {
            discard_and_fail(
                state,
                store,
                revision,
                spec,
                run,
                prepared.base_state_version,
                policy,
                "binding_serialize_failed",
                &err.to_string(),
            )
            .await;
            return None;
        }
    };
    let owner_username = store
        .user_by_id(&run.owner_user_id)
        .await
        .ok()
        .flatten()
        .map(|u| u.username);
    let account_id = revision
        .provider_account_id
        .as_deref()
        .and_then(|s| ProviderAccountId::try_from(s.to_owned()).ok())
        .unwrap_or_default();
    let meta = Hub::prepare_session(SessionRegistration {
        id: ids.session_id.clone(),
        provider: revision.provider_id.clone(),
        provider_version: generation.version.clone(),
        provider_generation_digest: generation.digest.clone(),
        provider_account_id: account_id,
        provider_auth_generation: generation.auth_generation,
        provider_behavior: Some(generation.behavior.clone()),
        machine_id: revision.runtime_machine_id.clone(),
        workspace_id: (!revision.workspace_id.is_empty()).then(|| revision.workspace_id.clone()),
        workspace_name: None,
        workspace_source_path: Some(prepared.cwd.clone()),
        execution_binding,
        cwd: prepared.cwd.clone(),
        title: format!("[Auto] {}", automation.title),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some(run.owner_user_id.clone()),
        owner_username,
    });
    // F10: Commit the `sessions` row durably BEFORE FK-binding `automation_runs.session_id`.
    if let Err(err) = Box::pin(crate::server::agents::policy::insert_automation(
        state, store, &meta, revision,
    ))
    .await
    {
        discard_and_fail(
            state,
            store,
            revision,
            spec,
            run,
            prepared.base_state_version,
            policy,
            "session_persist_failed",
            &err.to_string(),
        )
        .await;
        return None;
    }
    let bound_ok = store
        .bind_automation_run_launch(&BindRunLaunchInput {
            run_id: &run.id,
            expected_pause_epoch: run.pause_epoch,
            session_id: &ids.session_id,
            turn_id: &ids.turn_id,
            worker_epoch: &ids.worker_epoch,
            command_id: &ids.command_id,
            provider_generation_digest: &generation.digest,
            target_executor_digest: &prepared.target_executor_digest,
            workspace_incarnation_id: &prepared.workspace_incarnation_id,
            base_state_version: prepared.base_state_version,
            now_ms: now_ms(),
        })
        .await
        .unwrap_or(false);
    if !bound_ok {
        let _ = state
            .machine_control
            .execution_request(
                &revision.execution_machine_id,
                ExecRequest {
                    service_id: state.service_id.clone(),
                    machine_id: revision.execution_machine_id.clone(),
                    action: ExecAction::StopAutomationRun {
                        automation_id: run.automation_id.clone(),
                        run_id: run.id.clone(),
                        session_id: Some(ids.session_id.clone()),
                    },
                },
            )
            .await;
        let _ = commit_machine_checkpoint(
            state,
            &revision.execution_machine_id,
            &run.automation_id,
            &run.id,
            prepared.base_state_version,
            false,
        )
        .await;
        return None;
    }
    Some(meta)
}

impl Launch {
    /// Check everything again that can have changed while the prompt waited,
    /// and send it.
    async fn start(self, state: Arc<AppState>) -> Result<(), &'static str> {
        let state = &state;
        let policy = ServicePolicy::from_state(state);
        let Launch {
            store,
            revision,
            spec,
            run,
            prepared,
            ..
        } = &self;
        let now = now_ms();
        let current = store.get_automation_run(&run.id).await.ok().flatten();
        if current.is_none_or(|run| run.state != RunState::SessionStarting) {
            // The scheduler stops what the Machine prepared.
            state.automations.wake();
            return Err("the run was stopped");
        }
        match revalidate_handoff(state, store, run, policy, now).await {
            Ok(_) => {}
            Err(HandoffBlock::Cancelled(code)) => {
                discard_checkpoint(state, run, prepared.base_state_version).await;
                let _ = super::settle_cancelled(
                    state,
                    store,
                    run,
                    Some(spec),
                    policy.max_consecutive_failures,
                    code,
                    StateDisposition::Discarded,
                    None,
                    now,
                )
                .await;
                return Err(code);
            }
            Err(HandoffBlock::Failed { code, detail, .. }) => {
                self.fail(state, policy, code, &detail).await;
                return Err(code);
            }
        }
        let generation = resolve_provider_and_quota(
            state,
            store,
            run,
            revision,
            spec,
            self.runtime_profile,
            policy,
            now,
        )
        .await;
        let Some(generation) = generation else {
            discard_checkpoint(state, run, prepared.base_state_version).await;
            return Err("the Provider or its quota no longer allows the run");
        };
        if generation.digest != self.generation.digest {
            let detail = "The Provider changed while the run waited to start";
            self.fail(state, policy, "provider_generation_changed", detail)
                .await;
            return Err("the Provider changed");
        }
        self.send(state, policy).await
    }

    async fn fail(&self, state: &AppState, policy: ServicePolicy, code: &str, detail: &str) {
        self.fail_as(&self.run, state, policy, code, detail).await;
    }

    async fn fail_as(
        &self,
        run: &AutomationRunRecord,
        state: &AppState,
        policy: ServicePolicy,
        code: &str,
        detail: &str,
    ) {
        discard_and_fail(
            state,
            &self.store,
            &self.revision,
            &self.spec,
            run,
            self.prepared.base_state_version,
            policy,
            code,
            detail,
        )
        .await;
    }

    /// Create the session and send its prompt. A task of its own then follows
    /// the turn, so that this ends once the prompt is accepted.
    async fn send(self, state: &Arc<AppState>, policy: ServicePolicy) -> Result<(), &'static str> {
        const REFUSED: &str = "the run's session could not be created";
        const STOPPED: &str = "the run was stopped before its prompt was sent";
        let Self {
            store,
            automation,
            revision,
            run,
            prepared,
            ids,
            ..
        } = &self;
        let meta = persist_and_bind_run_session(
            state,
            store,
            automation,
            revision,
            &self.spec,
            run,
            &self.generation,
            prepared,
            self.runtime_profile,
            ids,
            policy,
        )
        .await
        .ok_or(REFUSED)?;
        if !still_executable(state, revision).await {
            return Err(REFUSED);
        }
        if !state.hub.project_persisted_session(meta)
            || Box::pin(crate::server::agents::policy::current(
                state,
                &ids.session_id,
            ))
            .await
            .is_err()
        {
            let detail = "Automation session projection or policy check failed";
            self.fail(state, policy, "session_projection_refused", detail)
                .await;
            return Err(REFUSED);
        }

        // F23: Subscribe BEFORE sending prompt so fast TurnEnds cannot be missed.
        let events = state.hub.subscribe();
        let prompt_body =
            build_run_prompt(automation, revision, run, &ids.turn_id, &prepared.preflight);
        let blocks = vec![ContentBlock::from(prompt_body)];
        let content_bytes = serde_json::to_vec(&blocks).unwrap_or_default();
        let content_digest = sha256_prefixed(&content_bytes);

        // F19: Authorize exact single-use prompt dispatch token at supervisor boundary.
        state.hub.register_automation_dispatch_token(
            &ids.session_id,
            AutomationDispatchToken {
                run_id: run.id.clone(),
                turn_id: ids.turn_id.clone(),
                command_id: ids.command_id.clone(),
                content_digest,
            },
        );

        // A stop from now on takes the token away. One before it is seen here.
        let prompt = AgentCommand::Prompt(blocks, Some(ids.command_id.clone()), None);
        let sent = if still_running(store, &run.id).await {
            state.supervisor.send(&ids.session_id, prompt)
        } else {
            Err(STOPPED.to_owned())
        };
        if let Err(err) = sent {
            state.hub.clear_automation_dispatch_token(&ids.session_id);
            if !still_running(store, &run.id).await {
                state.automations.wake();
                return Err(STOPPED);
            }
            // Its launch may have been written.
            let bound = AutomationRunRecord {
                session_id: Some(ids.session_id.clone()),
                ..run.clone()
            };
            self.fail_as(&bound, state, policy, "prompt_dispatch_failed", &err)
                .await;
            return Err("the prompt was refused");
        }

        let Self {
            mut run,
            ids,
            prepared,
            guard,
            turn,
            ..
        } = self;
        drop(turn);
        run.session_id = Some(ids.session_id);
        run.active_turn_id = Some(ids.turn_id);
        run.command_id = Some(ids.command_id);
        run.base_state_version = prepared.base_state_version;
        run.started_at_ms = Some(now_ms());
        run.state = RunState::Running;
        let state = Arc::clone(state);
        tokio::spawn(async move {
            let _guard = guard;
            observe_bound_run(state, run, Some(events)).await;
        });
        Ok(())
    }
}

/// Whether the run is bound and nobody stopped it. The scheduler settles a run
/// that is not; an unreadable one is not known to run, so it sends nothing.
async fn still_running(store: &Ledger, run: &str) -> bool {
    let run = store.get_automation_run(run).await;
    matches!(run, Ok(Some(run)) if run.state == RunState::Running)
}

#[allow(clippy::too_many_arguments)]
async fn settle_preflight_quiet(
    state: &AppState,
    store: &Ledger,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    run: &AutomationRunRecord,
    prepared: &AutomationPreparedV1,
    summary: Option<&str>,
    policy: ServicePolicy,
) {
    let now = now_ms();
    let checkpoint = commit_machine_checkpoint(
        state,
        &revision.execution_machine_id,
        &run.automation_id,
        &run.id,
        prepared.base_state_version,
        true,
    )
    .await;
    let (ver, dig, disp) = match checkpoint {
        Ok((disp, ver, dig)) => (
            (disp == StateDisposition::Committed).then_some(ver),
            (disp == StateDisposition::Committed).then_some(dig),
            disp,
        ),
        Err(CheckpointError::Transport(error)) => {
            tracing::warn!(
                run_id = %run.id,
                %error,
                "automation preflight checkpoint RPC uncertain; entering Settling"
            );
            // Uncertain whether Machine committed; stay in `Settling` for reconciliation.
            let _ = store
                .mark_automation_run_settling(
                    &run.id,
                    &[RunState::PreflightRunning, RunState::Running],
                    now,
                )
                .await;
            state
                .automations
                .record_backoff(&run.id, &revision.execution_machine_id, now);
            state.automations.wake();
            return;
        }
        Err(CheckpointError::Refused(code)) => {
            let _ = settle_failed(
                state,
                store,
                run,
                Some(spec),
                policy.max_consecutive_failures,
                "checkpoint_refused",
                &format!("Machine refused checkpoint commit: {code}"),
                StateDisposition::Unchanged,
                None,
                now,
            )
            .await;
            return;
        }
    };
    let is_scheduled = run.trigger_source != TriggerSource::Manual;
    let next_after = if is_scheduled {
        next_slot_after_completion(&run.automation_id, spec, now)
    } else {
        None
    };
    let headline = summary.filter(|s| !s.trim().is_empty()).map_or_else(
        || format!("{} (quiet preflight)", spec.title),
        str::to_owned,
    );
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run.id.clone(),
            terminal_state: RunState::Quiet,
            max_consecutive_failures: policy.max_consecutive_failures,
            headline: Some(headline),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: None,
            error_detail: None,
            committed_state_version: ver,
            state_digest: dig,
            state_disposition: Some(disp),
            notify_category: None,
            notify_expires_at_ms: None,
            next_slot_after_completion: next_after,
            update_schedule_anchor: is_scheduled,
            now_ms: now,
        })
        .await;
    state.automations.clear_backoff(&run.id);
    state.automations.wake();
}

#[derive(Debug, Clone)]
pub(super) enum CheckpointError {
    Transport(String),
    Refused(String),
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn discard_and_fail(
    state: &AppState,
    store: &Ledger,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    run: &AutomationRunRecord,
    base_state_version: i64,
    policy: ServicePolicy,
    code: &str,
    detail: &str,
) {
    if let Some(session_id) = run.session_id.as_deref()
        && state.supervisor.stop_automation_worker(session_id) != Ok(true)
    {
        end_unreported_worker(state, store, run, code).await;
    }
    let (disp, committed_state) = match commit_machine_checkpoint(
        state,
        &revision.execution_machine_id,
        &run.automation_id,
        &run.id,
        base_state_version,
        false,
    )
    .await
    {
        Ok((StateDisposition::Committed, ver, dig)) => {
            (StateDisposition::Committed, Some((ver, dig)))
        }
        Ok((disp, _, _)) => (disp, None),
        Err(_) => (StateDisposition::Discarded, None),
    };
    let _ = settle_failed(
        state,
        store,
        run,
        Some(spec),
        policy.max_consecutive_failures,
        code,
        detail,
        disp,
        committed_state,
        now_ms(),
    )
    .await;
}

pub(super) async fn commit_machine_checkpoint(
    state: &AppState,
    machine_id: &str,
    automation_id: &str,
    run_id: &str,
    base_state_version: i64,
    commit_state: bool,
) -> Result<(StateDisposition, i64, String), CheckpointError> {
    let resp = state
        .machine_control
        .execution_request(
            machine_id,
            ExecRequest {
                service_id: state.service_id.clone(),
                machine_id: machine_id.to_owned(),
                action: ExecAction::CommitAutomationCheckpoint {
                    automation_id: automation_id.to_owned(),
                    run_id: run_id.to_owned(),
                    base_state_version,
                    commit_state,
                },
            },
        )
        .await
        .map_err(CheckpointError::Transport)?;
    match resp {
        ExecResponse::AutomationCheckpoint {
            disposition,
            state_version,
            digest,
        } => {
            let parsed = StateDisposition::parse(&disposition).unwrap_or(if commit_state {
                StateDisposition::Unchanged
            } else {
                StateDisposition::Discarded
            });
            Ok((parsed, state_version, digest))
        }
        ExecResponse::AutomationRefused { code } => Err(CheckpointError::Refused(code)),
        ExecResponse::Refused { reason } => Err(CheckpointError::Refused(format!("{reason:?}"))),
        other => Err(CheckpointError::Transport(format!(
            "Unexpected checkpoint response: {other:?}"
        ))),
    }
}

async fn defer_run(
    state: &AppState,
    store: &Ledger,
    run: &AutomationRunRecord,
    spec: &AutomationSpecV1,
    defer_state: RunState,
    reason: &str,
    now: i64,
) {
    let max_defer_ms = if defer_state == RunState::DeferredQuota {
        parse_duration_ms(&spec.agent.quota_policy.max_defer).unwrap_or(12 * 3_600_000)
    } else {
        MACHINE_OFFLINE_DEFER_WINDOW_MS
    };
    let backoff = bounded_defer_backoff_ms(run.defer_attempts);
    // Preserve the original defer_expires_at_ms across retries (never extend deadline).
    let expires_at = run
        .defer_expires_at_ms
        .unwrap_or_else(|| now.saturating_add(max_defer_ms));
    let _ = store
        .defer_automation_run(
            &run.id,
            defer_state,
            now.saturating_add(backoff),
            expires_at,
            reason,
            now,
        )
        .await;
    state.automations.wake();
}

fn runtime_profile_for(profile: ExecutionProfile) -> AutomationRuntimeProfile {
    match profile {
        ExecutionProfile::ReadOnlyOffline => AutomationRuntimeProfile::ReadOnlyV1,
        ExecutionProfile::InteractiveApproval => AutomationRuntimeProfile::InteractiveV1,
        ExecutionProfile::TrustedUnattended => AutomationRuntimeProfile::UnattendedV1,
        ExecutionProfile::WorkspaceWriteUnattended => AutomationRuntimeProfile::WorkspaceWriteV1,
    }
}

fn build_run_prompt(
    automation: &AutomationRecord,
    revision: &AutomationRevisionRecord,
    run: &AutomationRunRecord,
    turn_id: &str,
    preflight: &AutomationPreflightOutcomeV1,
) -> String {
    let preflight_block = match preflight {
        AutomationPreflightOutcomeV1::Proceed {
            summary,
            context_payload,
        } => {
            let mut extra = String::from("\nPreflight Context:\n");
            if let Some(s) = summary.as_deref().filter(|s| !s.trim().is_empty()) {
                extra.push_str("- summary: ");
                extra.push_str(s);
                extra.push('\n');
            }
            if let Some(payload) = context_payload {
                extra.push_str("- payload: ");
                extra.push_str(&payload.to_string());
                extra.push('\n');
            }
            extra
        }
        _ => String::new(),
    };
    format!(
        "Cowboy Automation Run\n\
         - automation_id: {}\n\
         - slug: {}\n\
         - run_id: {}\n\
         - turn_id: {}\n\
         - revision_id: {}{}\n\
         When finished, call `matrix_execute` with action `automations.report_outcome` \
         (passing your structured AutomationOutcomeV1 JSON).\n\n\
         ---\n\n{}",
        automation.id,
        automation.slug,
        run.id,
        turn_id,
        revision.id,
        preflight_block,
        revision.prompt_text
    )
}
