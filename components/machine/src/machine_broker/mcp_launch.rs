//! Mandatory MCP metadata cannot be dropped during launch or adoption.
use super::{Broker, StartSession, account_worker};
use anyhow::{Context as _, Result, ensure};
use std::sync::Arc;

impl Broker {
    pub(super) fn mcp_launch_adoption_changed(&self, session: &StartSession) -> bool {
        let previous = self.sessions.lock().get(&session.session_id).cloned();
        let launch = self
            .workers
            .lock()
            .get(&session.session_id)
            .and_then(|worker| worker.snapshot.launch.clone());
        adoption_changed(session, previous.as_ref(), launch.as_ref())
    }
}

/// Whether `session` would move the declared or running placement. An
/// adopt-only declaration never spawns: it precedes a reload's reset, which
/// stops the old worker and relaunches from this declaration. Like a carried
/// account release it may therefore name a new MCP plan; the execution binding
/// must still be identical.
fn active_child_policy_count(session: &StartSession) -> usize {
    usize::from(session.subagent_policy.is_some())
        + usize::from(session.swarm_policy.is_some())
        + usize::from(session.workflow_agent_policy.is_some())
}

fn adoption_changed(
    session: &StartSession,
    previous: Option<&StartSession>,
    launch: Option<&StartSession>,
) -> bool {
    if active_child_policy_count(session) > 1 {
        return true;
    }
    let moved = |old: &StartSession| {
        old.execution_binding != session.execution_binding
            || old.subagent_policy != session.subagent_policy
            || old.swarm_policy != session.swarm_policy
            || old.workflow_agent_policy != session.workflow_agent_policy
            || (!session.adopt_only && old.mcp_plan != session.mcp_plan)
    };
    super::worker_launch::invalid_execution_binding(session)
        || previous.is_some_and(moved)
        || launch.is_some_and(moved)
}

pub(super) async fn ensure_donor_ensure_preconditions(
    broker: &Broker,
    session: &StartSession,
) -> Result<()> {
    ensure_session_donor_worker_supported(broker, session).await?;
    if broker
        .account_binding_matches(session, session.adopt_only)
        .await?
    {
        return Ok(());
    }
    // Launch-time exit reconciliation is too late if the durable binding
    // already refuses a compatible release advance. Retry admission once,
    // only after proving the dormant predecessor's tree exit. Adopt-only
    // reset declarations already use replacing=true and need no such proof.
    if broker
        .reconcile_dormant_account_worker_exit(&session.agent_key(), session)
        .await
        .inspect_err(|error| {
            tracing::debug!(session = %session.session_id, %error, "previous worker tree exit unconfirmed during Ensure");
        })
        .unwrap_or(false)
        && broker.account_binding_matches(session, false).await?
    {
        return Ok(());
    }
    anyhow::bail!("session subscription cannot change through worker adoption")
}

pub(super) async fn ensure_donor_reset_preconditions(
    broker: &Broker,
    session_id: &str,
    command_id: &str,
    session: &StartSession,
) -> Result<()> {
    if command_id.starts_with("reset-donor-") {
        let busy_or_upgraded = broker.workers.lock().get(session_id).is_some_and(|worker| {
            let snap = &worker.snapshot;
            let effective = snap
                .launch
                .as_ref()
                .and_then(|launch| {
                    launch
                        .provider_credential_auth_generation
                        .or(launch.provider_auth_generation)
                })
                .unwrap_or(0);
            let target = session
                .provider_credential_auth_generation
                .or(session.provider_auth_generation)
                .unwrap_or(0);
            let already_current = target > 0 && effective >= target;
            let idle = snap.state == crate::runtime_wire::WorkerState::Running
                && snap.current_turn_id.is_none()
                && snap.pending_permissions.is_empty()
                && !snap.native_cycle_active
                && snap.native_cycle_id.is_none()
                && !snap.has_worker_pins();
            already_current || !idle
        }) || broker
            .pending_commands
            .lock()
            .get(session_id)
            .is_some_and(|cmds| !cmds.is_empty());
        ensure!(
            !busy_or_upgraded,
            "worker is no longer idle or already upgraded for donor reset"
        );
    }
    ensure_session_donor_worker_supported(broker, session).await?;
    match broker.account_binding_matches(session, true).await {
        Ok(true) => Ok(()),
        Ok(false) => anyhow::bail!("session subscription cannot change through reset"),
        Err(error) => Err(error),
    }
}

pub(super) async fn ensure_session_donor_worker_supported(
    broker: &Broker,
    session: &StartSession,
) -> Result<()> {
    if session.provider_credential_auth_generation.is_none() {
        return Ok(());
    }
    let worker = broker
        .generation_commands
        .lock()
        .get(&session.generation)
        .cloned()
        .with_context(|| {
            format!(
                "no worker executable registered for generation {}",
                session.generation
            )
        })?;
    ensure_worker_accepts_credential_auth_generation(&worker).await
}

static DONOR_WORKER_CAPABILITY: std::sync::LazyLock<
    parking_lot::Mutex<std::collections::HashMap<std::path::PathBuf, bool>>,
> = std::sync::LazyLock::new(Default::default);

pub(super) fn generation_supports_donor_worker_sync(broker: &Broker, generation: &str) -> bool {
    let Some(worker) = broker.generation_commands.lock().get(generation).cloned() else {
        return false;
    };
    if let Some(accepted) = DONOR_WORKER_CAPABILITY.lock().get(&worker).copied() {
        return accepted;
    }
    let accepted = std::process::Command::new(&worker)
        .arg("--help")
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .contains("--provider-credential-auth-generation")
        });
    DONOR_WORKER_CAPABILITY.lock().insert(worker, accepted);
    accepted
}

/// Workers record `--provider-credential-auth-generation` in their CLI; probe
/// each executable once and fail closed before stopping an incumbent or
/// spawning a donor-backed native session on an older worker generation.
pub(super) async fn ensure_worker_accepts_credential_auth_generation(
    worker: &std::path::Path,
) -> Result<()> {
    let cached = DONOR_WORKER_CAPABILITY.lock().get(worker).copied();
    let accepted = if let Some(accepted) = cached {
        accepted
    } else {
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(worker)
                .arg("--help")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .context("worker capability probe timed out")??;
        let accepted = output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .contains("--provider-credential-auth-generation");
        DONOR_WORKER_CAPABILITY
            .lock()
            .insert(worker.to_path_buf(), accepted);
        accepted
    };
    ensure!(
        accepted,
        "this Machine's worker generation does not support native credential donor generations"
    );
    Ok(())
}

/// Workers record `--mcp-plan` in their CLI; probe each executable once.
pub(super) async fn ensure_worker_accepts_plan(worker: &std::path::Path) -> Result<()> {
    static ACCEPTED: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<std::path::PathBuf, bool>>,
    > = std::sync::LazyLock::new(Default::default);
    let cached = ACCEPTED.lock().get(worker).copied();
    let accepted = if let Some(accepted) = cached {
        accepted
    } else {
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(worker)
                .arg("--help")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .context("worker capability probe timed out")??;
        let accepted = output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("--mcp-plan");
        ACCEPTED.lock().insert(worker.to_path_buf(), accepted);
        accepted
    };
    ensure!(
        accepted,
        "this Machine's worker generation does not support MCP launch plans"
    );
    Ok(())
}

/// Workers record `--subagent-policy` in their CLI; probe each executable once
/// and fail closed before spawning a Tier B durable subagent on an older worker.
pub(super) async fn ensure_worker_accepts_subagent_policy(worker: &std::path::Path) -> Result<()> {
    static ACCEPTED: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<std::path::PathBuf, bool>>,
    > = std::sync::LazyLock::new(Default::default);
    let cached = ACCEPTED.lock().get(worker).copied();
    let accepted = if let Some(accepted) = cached {
        accepted
    } else {
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(worker)
                .arg("--help")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .context("worker capability probe timed out")??;
        let accepted = output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("--subagent-policy");
        ACCEPTED.lock().insert(worker.to_path_buf(), accepted);
        accepted
    };
    ensure!(
        accepted,
        "this Machine's worker generation does not support durable subagent launch policies"
    );
    Ok(())
}

/// Workers record `--swarm-policy` in their CLI; probe each executable once
/// and fail closed before spawning a Stage 3 Swarm worker on an older worker.
pub(super) async fn ensure_worker_accepts_swarm_policy(worker: &std::path::Path) -> Result<()> {
    static ACCEPTED: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<std::path::PathBuf, bool>>,
    > = std::sync::LazyLock::new(Default::default);
    let cached = ACCEPTED.lock().get(worker).copied();
    let accepted = if let Some(accepted) = cached {
        accepted
    } else {
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(worker)
                .arg("--help")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .context("worker capability probe timed out")??;
        let accepted = output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("--swarm-policy");
        ACCEPTED.lock().insert(worker.to_path_buf(), accepted);
        accepted
    };
    ensure!(
        accepted,
        "this Machine's worker generation does not support Swarm worker launch policies"
    );
    Ok(())
}

/// Workers record `--workflow-agent-policy` in their CLI; probe each executable
/// once and fail closed before spawning a Stage 4 workflow child agent on an
/// older worker generation.
pub(crate) async fn ensure_worker_accepts_workflow_agent_policy(
    worker: &std::path::Path,
) -> Result<()> {
    static ACCEPTED: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<std::path::PathBuf, bool>>,
    > = std::sync::LazyLock::new(Default::default);
    let cached = ACCEPTED.lock().get(worker).copied();
    let accepted = if let Some(accepted) = cached {
        accepted
    } else {
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(worker)
                .arg("--help")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .context("worker capability probe timed out")??;
        let accepted = output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("--workflow-agent-policy");
        ACCEPTED.lock().insert(worker.to_path_buf(), accepted);
        accepted
    };
    ensure!(
        accepted,
        "this Machine's worker generation does not support workflow agent launch policies"
    );
    Ok(())
}

/// Outcome of probing a worker executable for `managed-resume-v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManagedResumeProbe {
    /// Confirmed exit 0 from `--check-capability managed-resume-v1`.
    Supported,
    /// Confirmed non-zero exit (retained/older worker binary).
    Unsupported,
    /// Transient timeout or spawn error; never cached and safe to retry.
    Inconclusive,
}

/// Probe whether `worker` supports trusted `managed_session_id` resume in its
/// account-sandbox execution descriptor (`--check-capability managed-resume-v1`).
/// Confirmed results are cached per `(resolved_path, size, modified)`; transient
/// errors return [`ManagedResumeProbe::Inconclusive`] without poisoning the cache.
pub(crate) async fn probe_worker_managed_resume(worker: &std::path::Path) -> ManagedResumeProbe {
    probe_worker_capability(worker, "managed-resume-v1").await
}

/// Probe one `--check-capability` name of `worker`, cached as above.
pub(crate) async fn probe_worker_capability(
    worker: &std::path::Path,
    capability: &'static str,
) -> ManagedResumeProbe {
    type CacheKey = (&'static str, std::path::PathBuf, u64, std::time::SystemTime);
    static SUPPORTED: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<CacheKey, bool>>,
    > = std::sync::LazyLock::new(Default::default);
    let key = std::fs::canonicalize(worker).ok().and_then(|path| {
        let meta = std::fs::metadata(&path).ok()?;
        Some((capability, path, meta.len(), meta.modified().ok()?))
    });
    if let Some(key) = &key
        && let Some(cached) = SUPPORTED.lock().get(key).copied()
    {
        return if cached {
            ManagedResumeProbe::Supported
        } else {
            ManagedResumeProbe::Unsupported
        };
    }
    let mut attempts = 0;
    let output = loop {
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(worker)
                .args(["--check-capability", capability])
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await;
        match result {
            Ok(Err(error)) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 20 => {
                attempts += 1;
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            Ok(Ok(output)) => break Some(output),
            _ => break None,
        }
    };
    let Some(output) = output else {
        return ManagedResumeProbe::Inconclusive;
    };
    let supported = output.status.success();
    if let Some(key) = key {
        SUPPORTED.lock().insert(key, supported);
    }
    if supported {
        ManagedResumeProbe::Supported
    } else {
        ManagedResumeProbe::Unsupported
    }
}

pub(super) async fn ensure_worker_supports_managed_resume(worker: &std::path::Path) -> Result<()> {
    ensure!(
        probe_worker_managed_resume(worker).await == ManagedResumeProbe::Supported,
        "this Machine's worker generation does not support managed session resume"
    );
    Ok(())
}

/// Cache `session` as the declaration every Machine-owned relaunch (reset,
/// cutover) starts from. A worker reports its launch from its own CLI, which
/// never carries the session-extension switches, and a Controller adoption is
/// seeded from that report; neither `reported` form may drop the declared
/// switches, without which an MCP launch is refused (2026-11-20,
/// sess-1795152728753 crashed on reload).
/// Preserve the broker's incumbent immutable `SessionExtensions.experiment`
/// when a legacy Controller or worker report redeclares the same session
/// incarnation without experiment overrides (`extensions: None` or
/// `extensions: Some(SessionExtensions { experiment: None, .. })`).
pub(super) fn preserve_incumbent_extensions(
    incoming: &mut StartSession,
    incumbent: Option<&StartSession>,
    preserve_full_when_missing: bool,
) {
    let Some(existing_ext) = incumbent.and_then(|d| d.extensions.as_ref()) else {
        return;
    };
    match incoming.extensions.as_mut() {
        None if preserve_full_when_missing => {
            incoming.extensions = Some(existing_ext.clone());
        }
        Some(incoming_ext)
            if incoming_ext.experiment.is_none() && existing_ext.experiment.is_some() =>
        {
            incoming_ext.experiment = existing_ext.experiment.clone();
        }
        _ => {}
    }
}

pub(super) fn declare(
    sessions: &mut std::collections::HashMap<String, StartSession>,
    session: &mut StartSession,
    reported: bool,
) {
    if let Some(declared) = sessions.get(&session.session_id) {
        preserve_incumbent_extensions(session, Some(declared), reported);
        // Never let a stale worker report clear or alter Controller's
        // trusted launch policy.
        if reported
            && (declared.subagent_policy.is_some()
                || declared.swarm_policy.is_some()
                || declared.workflow_agent_policy.is_some())
        {
            session.subagent_policy = declared.subagent_policy.clone();
            session.swarm_policy = declared.swarm_policy.clone();
            session.workflow_agent_policy = declared.workflow_agent_policy.clone();
        }
    }
    if active_child_policy_count(session) > 1 {
        tracing::error!(
            session = %session.session_id,
            "refusing declaration carrying multiple child launch policies"
        );
        return;
    }
    sessions.insert(session.session_id.clone(), session.clone());
}

/// Whether a Machine-owned relaunch can start from this declaration. An MCP
/// launch without the session-extension switches is refused, so a cutover
/// keeps the running worker until the Controller declares them (it does on
/// every reconnect); stopping it first crashed the session (2026-11-25,
/// sess-1794380205511 after an OVH Machine restart).
pub(super) fn relaunchable(session: &StartSession) -> bool {
    session.mcp_plan.is_none() || session.extensions.is_some()
}

pub(super) fn same_placement(old: &StartSession, session: &StartSession) -> bool {
    old.cwd == session.cwd && old.mcp_plan == session.mcp_plan
}

/// An installed Provider whose local launcher mounts MCP bindings.
fn mounts_locally(installed: &crate::machine_plugins::ProviderLaunchContext) -> bool {
    use crate::native_mcp_launch::{PROVIDER_ENV, PROVIDER_V1};
    installed.environment.get(PROVIDER_ENV).map(String::as_str) == Some(PROVIDER_V1)
}

pub(super) fn validate(
    session: &StartSession,
    provider: Option<&crate::machine_plugins::ProviderLaunchContext>,
) -> Result<()> {
    if let Some(plan) = &session.mcp_plan {
        plan.validate()?;
        ensure!(
            !session.system
                && session.extensions.is_some()
                && provider.is_some_and(|installed| {
                    installed.mcp_bindings
                        && match &session.execution_binding {
                            Some(binding) => {
                                installed.execution_jsonrpc
                                    && binding
                                        .decode()
                                        .is_ok_and(|binding| binding.managed.is_none())
                            }
                            None => mounts_locally(installed),
                        }
                }),
            "MCP launch requires an ordinary session and a Provider that mounts bindings there"
        );
    }
    Ok(())
}

/// The selected worker must accept this session's plan. Without an execution
/// binding an older worker would refuse it only after starting.
pub(super) async fn ensure_worker_accepts_session_plan(
    worker: &std::path::Path,
    session: &StartSession,
) -> Result<()> {
    ensure_worker_accepts_plan(worker).await?;
    ensure!(
        session.execution_binding.is_some()
            || probe_worker_capability(worker, crate::native_mcp_launch::WORKER_CAPABILITY).await
                == ManagedResumeProbe::Supported,
        "this Machine's worker generation does not support MCP bindings in local sessions"
    );
    Ok(())
}

impl Broker {
    /// Session extensions are resolved from this Machine's own active Plugins.
    /// Without a required MCP plan a failure disables them explicitly: the
    /// session starts without memory and never falls back to a host enrollment.
    pub(super) async fn launch_extensions_environment(
        &self,
        session: &StartSession,
    ) -> Result<Option<String>> {
        let Some(switches) = session.extensions.clone() else {
            return Ok(None);
        };
        let written = match self.args.call_context_root.clone() {
            None => Err(anyhow::anyhow!(
                "Machine has no state root for session extensions"
            )),
            Some(root) => {
                let store = Arc::clone(&self.args.provider_store);
                let session_id = session.session_id.clone();
                let bound_mcp_path = switches
                    .experiment
                    .as_deref()
                    .and_then(|exp| exp.memory_mcp_path.as_deref());
                let memory_access = self
                    .args
                    .memory_relay
                    .as_ref()
                    .filter(|_| !session.system)
                    .map(|relay| {
                        relay.register_session_mcp_path(&session.session_id, bound_mcp_path);
                        relay.agent_access(&session.agent_key())
                    });
                let mcp_plan = session.mcp_plan.clone();
                tokio::task::spawn_blocking(move || {
                    store.write_session_extensions(
                        &root,
                        &session_id,
                        switches,
                        memory_access,
                        mcp_plan.as_deref(),
                    )
                })
                .await
                .context("session extensions write task failed")
                .and_then(|result| result)
            }
        };
        let value = match written {
            Ok(path) => path.display().to_string(),
            Err(error) => {
                if session.mcp_plan.is_some() {
                    return Err(error.context("required MCP launch descriptor unavailable"));
                }
                tracing::warn!(
                    session = %session.session_id,
                    error = %format!("{error:#}"),
                    "session extensions disabled for this launch"
                );
                crate::machine_plugins::SESSION_EXTENSIONS_DISABLED.to_owned()
            }
        };
        Ok(Some(value))
    }
}

pub(super) fn requires_launch(session: &StartSession) -> bool {
    !session.provider_account_id.is_default() || session.mcp_plan.is_some()
}

pub(super) fn binding_matches(previous: &StartSession, incoming: &StartSession) -> bool {
    if active_child_policy_count(previous) > 1 || active_child_policy_count(incoming) > 1 {
        return false;
    }
    account_worker::binding_matches(previous, incoming)
        && previous.subagent_policy == incoming.subagent_policy
        && previous.swarm_policy == incoming.swarm_policy
        && previous.workflow_agent_policy == incoming.workflow_agent_policy
        && previous.mcp_plan == incoming.mcp_plan
        && (previous.mcp_plan.is_none()
            || (previous.provider == incoming.provider
                && previous.provider_version == incoming.provider_version
                && previous.provider_generation_digest == incoming.provider_generation_digest
                && previous.provider_auth_generation == incoming.provider_auth_generation
                && previous.provider_credential_auth_generation
                    == incoming.provider_credential_auth_generation))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    fn worker(root: &std::path::Path, name: &str, help: &str) -> std::path::PathBuf {
        let path = root.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{help}'\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn only_an_adopt_only_declaration_may_name_a_new_mcp_plan() {
        let plan = |descriptor: &str| {
            Some(Box::new(
                serde_json::from_value::<crate::mcp_binding::NativeLaunchPlan>(
                    serde_json::json!({"schema":1,"command":"/bin/cowboy",
                        "bindings":[{"name":"suger","descriptor":descriptor}]}),
                )
                .unwrap(),
            ))
        };
        let running: super::StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"s","provider":"claude-code","cwd":"/w","generation":"g"
        }))
        .unwrap();
        let mut running = running;
        running.mcp_plan = plan("/old.json");
        let mut current = running.clone();
        current.mcp_plan = plan("/new.json");
        assert!(super::adoption_changed(&current, Some(&running), None));
        assert!(super::adoption_changed(&current, None, Some(&running)));
        current.adopt_only = true;
        assert!(!super::adoption_changed(
            &current,
            Some(&running),
            Some(&running)
        ));
        // The execution binding stays exact even for a reload's declaration.
        current.execution_binding = Some(crate::execution_environment::fixture());
        assert!(super::adoption_changed(
            &current,
            Some(&running),
            Some(&running)
        ));
    }

    #[test]
    fn a_cutover_never_stops_a_worker_it_cannot_relaunch() {
        let mut session: super::StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"s","provider":"claude-code","cwd":"/w","generation":"g"
        }))
        .unwrap();
        assert!(super::relaunchable(&session));
        session.mcp_plan = Some(Box::new(
            serde_json::from_value(serde_json::json!({"schema":1,"command":"/bin/cowboy",
                "bindings":[{"name":"suger","descriptor":"/d.json"}]}))
            .unwrap(),
        ));
        // A worker's own report never carries the switches.
        assert!(!super::relaunchable(&session));
        session.extensions = Some(crate::runtime_wire::SessionExtensions {
            schema: crate::runtime_wire::SESSION_EXTENSIONS_SCHEMA,
            memory_tools: false,
            memory_recall: false,
            experiment: None,
        });
        assert!(super::relaunchable(&session));
    }

    #[tokio::test]
    async fn a_retained_worker_without_mcp_plan_is_refused_before_launch() {
        let root = tempfile::tempdir().unwrap();
        let current = worker(
            root.path(),
            "current",
            "--execution-binding <B>\n--mcp-plan <P>",
        );
        let retained = worker(root.path(), "retained", "--execution-binding <B>");
        super::ensure_worker_accepts_plan(&current).await.unwrap();
        let error = super::ensure_worker_accepts_plan(&retained)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not support MCP launch plans")
        );
    }

    #[tokio::test]
    async fn a_local_plan_needs_a_worker_and_provider_that_declare_it() {
        let root = tempfile::tempdir().unwrap();
        let script = |name: &str, capability: &str| {
            let path = root.path().join(name);
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = --check-capability ]; then [ \"$2\" = {capability} ]; exit $?; fi\necho --mcp-plan\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let current = script("current", "local-mcp-v1");
        let retained = script("retained", "managed-resume-v1");
        let mut session: super::StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"s","provider":"claude-code","cwd":"/w","generation":"g",
            "mcp_plan":{"schema":1,"command":"/bin/matrix",
                "bindings":[{"name":"suger","descriptor":"/d.json"}]}
        }))
        .unwrap();
        super::ensure_worker_accepts_session_plan(&current, &session)
            .await
            .unwrap();
        assert!(
            super::ensure_worker_accepts_session_plan(&retained, &session)
                .await
                .is_err()
        );
        session.execution_binding = Some(crate::execution_environment::fixture());
        super::ensure_worker_accepts_session_plan(&retained, &session)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn managed_resume_probe_tracks_the_selected_worker_executable() {
        let root = tempfile::tempdir().unwrap();
        let capable = root.path().join("capable-worker");
        std::fs::write(
            &capable,
            "#!/bin/sh\n[ \"$1\" = \"--check-capability\" ] && [ \"$2\" = \"managed-resume-v1\" ]\n",
        )
        .unwrap();
        std::fs::set_permissions(&capable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let legacy = root.path().join("legacy-worker");
        std::fs::write(&legacy, "#!/bin/sh\nexit 2\n").unwrap();
        std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            super::probe_worker_managed_resume(&capable).await,
            super::ManagedResumeProbe::Supported
        );
        super::ensure_worker_supports_managed_resume(&capable)
            .await
            .unwrap();
        assert_eq!(
            super::probe_worker_managed_resume(&legacy).await,
            super::ManagedResumeProbe::Unsupported
        );
        let error = super::ensure_worker_supports_managed_resume(&legacy)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not support managed session resume")
        );

        // A transient spawn failure (e.g. non-executable mode -> EACCES) reports
        // Inconclusive without poisoning the cache once the binary is runnable.
        let transient = root.path().join("transient-worker");
        std::fs::write(
            &transient,
            "#!/bin/sh\n[ \"$1\" = \"--check-capability\" ] && [ \"$2\" = \"managed-resume-v1\" ]\n",
        )
        .unwrap();
        std::fs::set_permissions(&transient, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            super::probe_worker_managed_resume(&transient).await,
            super::ManagedResumeProbe::Inconclusive
        );
        std::fs::set_permissions(&transient, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            super::probe_worker_managed_resume(&transient).await,
            super::ManagedResumeProbe::Supported
        );
    }
}
