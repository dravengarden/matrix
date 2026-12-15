//! Launch preparation for `Broker::spawn_worker`: the exact Provider
//! generation, placement checks, the session environment and the previous
//! direct owner. Spawning, PID ownership and reaping stay in the caller.

use super::*;

use crate::machine_plugins::ProviderLaunchContext;
use cowboy_provider_sdk::ProviderBehaviorContract;
use std::os::unix::fs::DirBuilderExt as _;

pub(super) type WorkerExit = oneshot::Receiver<Result<std::process::ExitStatus>>;

/// Ownership changed while a cold launch was waiting. This is not a worker
/// generation failure and must never trigger a fallback or crash projection.
#[derive(Debug)]
pub(super) struct DirectLaunchContended;
impl std::fmt::Display for DirectLaunchContended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Direct worker acquired a process owner during launch")
    }
}
impl std::error::Error for DirectLaunchContended {}

impl Broker {
    /// Release launch ownership only after readiness has been observed. A drain
    /// status received during startup could not admit its own cutover.
    pub(super) fn finish_launch(&self, session_id: &str, ready: bool) {
        {
            let mut launching = self.launching.lock();
            self.preconnect_rolls.lock().remove(session_id);
            launching.remove(session_id);
        }
        if ready {
            self.maybe_cutover(session_id);
        }
    }

    /// A credential roll is session-local, not a reason to quarantine or fall
    /// back to another worker generation. Re-resolve all launch inputs after a
    /// confirmed refusal, but bound retries if credentials keep changing.
    pub(super) async fn retry_portable_launch<T, F, Fut>(
        &self,
        session_id: &str,
        mut attempt: F,
    ) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        const MAX_ATTEMPTS: usize = 3;
        for number in 1..=MAX_ATTEMPTS {
            self.check_worker_launch_allowed(session_id)?;
            match attempt().await {
                Err(error)
                    if number < MAX_ATTEMPTS
                        && crate::machine_plugins::MachinePluginStore::portable_launch_credentials_changed(&error)
                        && error
                            .downcast_ref::<systemd_exit::GateRefusal>()
                            .is_none_or(systemd_exit::GateRefusal::settled) =>
                {
                    tracing::warn!(
                        session = session_id,
                        attempt = number,
                        error = %format!("{error:#}"),
                        "portable credentials advanced during launch; resolving again"
                    );
                }
                result => return result,
            }
        }
        unreachable!("final launch attempt returns")
    }

    pub(super) fn check_worker_launch_allowed(&self, session_id: &str) -> Result<()> {
        ensure!(
            !self.account_session_stopped(session_id),
            "account session is quiesced"
        );
        ensure!(
            !self.cancelled_sessions.lock().contains(session_id),
            "session {session_id} was deleted during launch"
        );
        ensure!(
            !self.resetting_sessions.lock().contains_key(session_id),
            "session {session_id} was reset during launch"
        );
        Ok(())
    }

    pub(super) async fn await_previous_worker_exit(&self, session: &StartSession) -> Result<()> {
        match self.args.spawn_mode {
            SpawnMode::Direct => self.await_previous_direct_worker(session).await,
            SpawnMode::SystemdUser => {
                let unit = worker_unit_name(&self.args.socket, &session.session_id);
                prepare_transient_unit(&unit).await?;
                if !session.provider_account_id.is_default() {
                    // The stable unit is collected: prove the previous named
                    // incarnation's tree exit before the journal admits this
                    // launch (its own reaper is lost across a host restart).
                    systemd_exit::confirm_replaced_unit(
                        &self.args.provider_store,
                        &session.session_id,
                        &format!("{unit}.service"),
                    )
                    .await
                    .context("previous named worker tree exit unconfirmed")?;
                }
                Ok(())
            }
        }
    }

    pub(super) async fn spawn_and_wait_ready(&self, session: &StartSession) -> Result<()> {
        self.check_worker_launch_allowed(&session.session_id)?;
        self.clear_terminal_exit_state(&session.session_id);
        self.session_states
            .lock()
            .insert(session.session_id.clone(), WorkerState::Starting);
        let _admission = self.admit_launch(&session.session_id).await?;
        let result = self
            .retry_portable_launch(&session.session_id, || async {
                let worker_exit = self.spawn_worker(session).await?;
                self.wait_worker_ready(session, worker_exit).await
            })
            .await;
        self.settle_direct_launch_result(&session.session_id, result)
            .await
    }

    pub(super) async fn wait_worker_ready(
        &self,
        session: &StartSession,
        mut worker_exit: WorkerExit,
    ) -> Result<()> {
        let deadline = tokio::time::Instant::now() + self.args.worker_ready_timeout;
        loop {
            if self.cancelled_sessions.lock().contains(&session.session_id) {
                self.force_recycle_failed_start(&session.session_id).await;
                anyhow::bail!("session {} was deleted during launch", session.session_id);
            }
            let state = self
                .workers
                .lock()
                .get(&session.session_id)
                .filter(|worker| worker.snapshot.generation == session.generation)
                .map(|worker| worker.snapshot.state)
                .or_else(|| self.session_states.lock().get(&session.session_id).copied());
            match state {
                Some(WorkerState::Running | WorkerState::Busy | WorkerState::Draining) => {
                    return Ok(());
                }
                Some(WorkerState::Exited | WorkerState::Crashed) => {
                    let detail = self.startup_failures.lock().remove(&session.session_id);
                    self.force_recycle_failed_start(&session.session_id).await;
                    if let Some(detail) = detail {
                        anyhow::bail!(
                            "worker {} entered {state:?} before readiness: {detail}",
                            session.session_id
                        );
                    }
                    anyhow::bail!(
                        "worker {} entered {state:?} before readiness",
                        session.session_id
                    );
                }
                Some(WorkerState::Starting) | None => {}
            }
            if tokio::time::Instant::now() >= deadline {
                self.force_recycle_failed_start(&session.session_id).await;
                anyhow::bail!(
                    "worker {} did not become ready within {:?}",
                    session.session_id,
                    self.args.worker_ready_timeout
                );
            }
            tokio::select! {
                exit = &mut worker_exit => {
                    // The gate refused before registration. Its reaper already tried
                    // to settle the exact launch; do not queue a Stop for the next
                    // worker or retry an unconfirmed tree exit.
                    let exit = match exit {
                        Ok(Err(error)) if error.is::<systemd_exit::GateRefusal>() => {
                            return Err(error.context("starting transient worker unit"));
                        }
                        other => other,
                    };
                    let detail = self.startup_failures.lock().remove(&session.session_id);
                    self.force_recycle_failed_start(&session.session_id).await;
                    if let Some(detail) = detail {
                        anyhow::bail!(
                            "worker {} exited before readiness: {detail}",
                            session.session_id
                        );
                    }
                    match exit {
                        Ok(Ok(status)) => anyhow::bail!(
                            "worker {} exited before readiness with {status}",
                            session.session_id
                        ),
                        Ok(Err(error)) => return Err(error.context(format!(
                            "waiting for worker {} failed before readiness",
                            session.session_id
                        ))),
                        Err(_) => anyhow::bail!(
                            "worker {} exit monitor stopped before readiness",
                            session.session_id
                        ),
                    }
                }
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    }

    pub(super) fn record_launch_failure(&self, session_id: &str, error: &anyhow::Error) -> String {
        let detail = format!("{error:#}");
        if error.is::<DirectLaunchContended>() {
            return detail;
        }
        self.startup_failures
            .lock()
            .insert(session_id.to_owned(), detail.clone());
        self.publish_session_state(session_id, WorkerState::Crashed);
        detail
    }
}

pub(super) fn should_recycle_for_explicit_revive(
    worker: &WorkerSnapshot,
    desired_generation: &str,
) -> bool {
    matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
        || (!desired_generation.is_empty()
            && worker.generation != desired_generation
            && worker.drain_requested
            && worker.current_turn_id.is_none()
            && worker.pending_permissions.is_empty()
            && !worker.has_worker_pins()
            && matches!(worker.state, WorkerState::Running | WorkerState::Draining))
}

impl Broker {
    /// The registered worker for this generation. A retained bundle may predate
    /// MCP launch plans, so an MCP launch is refused before it starts a worker
    /// that would exit on the unknown argument.
    pub(super) async fn launch_worker_command(
        &self,
        session: &StartSession,
        provider: Option<&ProviderLaunchContext>,
    ) -> Result<PathBuf> {
        let worker = self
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
        if session.provider_credential_auth_generation.is_some() {
            super::mcp_launch::ensure_worker_accepts_credential_auth_generation(&worker).await?;
        }
        if session.mcp_plan.is_some() {
            super::mcp_launch::ensure_worker_accepts_plan(&worker).await?;
        }
        if session.delegation_launch.is_some() {
            ensure_worker_accepts_delegation_launch(&worker).await?;
        }
        let active_policies = usize::from(session.subagent_policy.is_some())
            + usize::from(session.swarm_policy.is_some())
            + usize::from(session.workflow_agent_policy.is_some());
        anyhow::ensure!(
            active_policies <= 1,
            "session cannot carry multiple child launch policies"
        );
        if let Some(policy) = &session.subagent_policy {
            policy.validate().map_err(anyhow::Error::msg)?;
            super::mcp_launch::ensure_worker_accepts_subagent_policy(&worker).await?;
        }
        if let Some(policy) = &session.swarm_policy {
            policy.validate().map_err(anyhow::Error::msg)?;
            super::mcp_launch::ensure_worker_accepts_swarm_policy(&worker).await?;
        }
        if let Some(policy) = &session.workflow_agent_policy {
            policy.validate().map_err(anyhow::Error::msg)?;
            super::mcp_launch::ensure_worker_accepts_workflow_agent_policy(&worker).await?;
        }
        if requires_managed_resume_worker(
            session,
            provider.map(|context| &context.managed_continue_profiles),
        ) {
            super::mcp_launch::ensure_worker_supports_managed_resume(&worker).await?;
        }
        Ok(worker)
    }

    /// Populate arguments for the exact worker inside either spawn envelope.
    pub(super) async fn push_worker_args(
        &self,
        command: &mut Command,
        worker: &Path,
        session: &StartSession,
    ) -> Result<()> {
        command
            .arg("--socket")
            .arg(&self.args.socket)
            .arg("--session-id")
            .arg(&session.session_id)
            .arg("--provider")
            .arg(&session.provider)
            .arg("--provider-version")
            .arg(&session.provider_version)
            .arg("--provider-generation-digest")
            .arg(&session.provider_generation_digest)
            .arg("--cwd")
            .arg(&session.cwd)
            .arg("--generation")
            .arg(&session.generation);
        self.push_launch_identity_args(command, session)?;
        push_initial_config_preferences_arg(command, worker, session).await;
        if let Some(binding) = &session.execution_binding {
            command
                .arg("--execution-binding")
                .arg(serde_json::to_string(binding)?);
        }
        if self.args.spawn_mode == SpawnMode::Direct
            && let Some(fallback_for) = &session.fallback_for
        {
            command.env("COWBOY_FALLBACK_FOR", fallback_for);
        }
        if let Some(resume) = &session.agent_session_id {
            command.arg("--resume").arg(resume);
        } else if let Some(fork) = &session.native_fork {
            command.arg("--fork-from").arg(&fork.agent_session_id);
            if let Some(message_id) = &fork.message_id {
                command.arg("--fork-message-id").arg(message_id);
            }
        }
        if session.system {
            command.arg("--system");
        }
        Ok(())
    }

    /// Optional worker arguments that pin the authenticated account and MCP plan.
    pub(super) fn push_launch_identity_args(
        &self,
        command: &mut Command,
        session: &StartSession,
    ) -> Result<()> {
        if let Some(auth_generation) = session.provider_auth_generation {
            command
                .arg("--provider-auth-generation")
                .arg(auth_generation.to_string());
        }
        if let Some(credential_auth_generation) = session.provider_credential_auth_generation {
            command
                .arg("--provider-credential-auth-generation")
                .arg(credential_auth_generation.to_string());
        }
        if !session.provider_account_id.is_default() {
            command
                .arg("--provider-account-id")
                .arg(session.provider_account_id.as_str());
            if self.args.spawn_mode == SpawnMode::SystemdUser {
                command.arg("--launch-gate");
            }
        }
        if let Some(plan) = &session.mcp_plan {
            command.arg("--mcp-plan").arg(serde_json::to_string(plan)?);
        }
        if let Some(launch) = &session.delegation_launch {
            command
                .arg("--delegation-launch")
                .arg(serde_json::to_string(launch)?);
        }
        if let Some(policy) = &session.subagent_policy {
            policy.validate().map_err(anyhow::Error::msg)?;
            command
                .arg("--subagent-policy")
                .arg(serde_json::to_string(policy)?);
        }
        if let Some(policy) = &session.swarm_policy {
            policy.validate().map_err(anyhow::Error::msg)?;
            command
                .arg("--swarm-policy")
                .arg(serde_json::to_string(policy)?);
        }
        if let Some(policy) = &session.workflow_agent_policy {
            policy.validate().map_err(anyhow::Error::msg)?;
            command
                .arg("--workflow-agent-policy")
                .arg(serde_json::to_string(policy)?);
        }
        Ok(())
    }

    /// Verify and resolve the exact Provider generation this launch runs.
    pub(super) async fn resolve_launch_provider(
        &self,
        session: &StartSession,
    ) -> Result<Option<ProviderLaunchContext>> {
        self.args.provider_store.check_custody_session(
            &session.provider,
            &session.provider_account_id,
            &session.agent_key(),
        )?;
        // Verification reads and hashes the retained runtime; keep that file
        // work off the broker's async workers so other sessions keep flowing.
        let verification_started = Instant::now();
        anyhow::ensure!(
            session.provider_account_id.is_default()
                || (!session.provider_generation_digest.is_empty()
                    && session.provider_auth_generation.is_some()),
            "Named account requires an exact authenticated Provider generation"
        );
        let provider = if session.provider_generation_digest.is_empty() {
            None
        } else {
            let store = Arc::new(
                self.args
                    .provider_store
                    .for_account(&session.provider_account_id)?,
            );
            let (provider_id, digest, auth_generation, credential_auth_generation) = (
                session.provider.clone(),
                session.provider_generation_digest.clone(),
                session.provider_auth_generation,
                session.provider_credential_auth_generation,
            );
            // An Operator install fences the Plugin until it resolves (about a
            // minute for a Provider upgrade). A start in that window waits for
            // the install rather than reporting a crashed Agent; a fence with
            // no live installer still fails at once for reconciliation.
            let install_deadline = Instant::now() + PROVIDER_INSTALL_LAUNCH_WAIT;
            loop {
                let (launch, install_in_progress) = {
                    let (store, provider_id, digest) =
                        (Arc::clone(&store), provider_id.clone(), digest.clone());
                    tokio::task::spawn_blocking(move || {
                        let launch = store.launch_context_with_credentials(
                            &provider_id,
                            &digest,
                            auth_generation,
                            credential_auth_generation,
                        );
                        let in_progress =
                            launch.is_err() && store.install_in_progress(&provider_id);
                        (launch, in_progress)
                    })
                    .await
                    .context("Provider launch verification task failed")?
                };
                match launch {
                    Ok(launch) => break Some(launch),
                    Err(error)
                        if install_in_progress
                            && Instant::now() < install_deadline
                            && !self.cancelled_sessions.lock().contains(&session.session_id) =>
                    {
                        tracing::info!(
                            session = %session.session_id,
                            provider = %provider_id,
                            %error,
                            "worker launch waiting for Provider installation"
                        );
                        tokio::time::sleep(PROVIDER_INSTALL_LAUNCH_POLL).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        tracing::info!(
            session = %session.session_id,
            provider = %session.provider,
            verification_ms = verification_started.elapsed().as_millis(),
            "worker launch context prepared"
        );
        Ok(provider)
    }

    /// Resolve Provider behavior, validate launch placement, and build the
    /// session environment every launch mode passes to the worker.
    pub(super) async fn prepare_launch_environment(
        &self,
        session: &StartSession,
        provider: &Option<ProviderLaunchContext>,
    ) -> Result<Vec<(&'static str, String)>> {
        let behavior = provider.as_ref().map_or_else(
            || {
                session
                    .provider_behavior
                    .clone()
                    .unwrap_or_else(|| crate::provider_behavior::legacy_behavior(&session.provider))
            },
            |provider| provider.behavior.clone(),
        );
        validate_launch_placement(session, provider, &behavior)?;
        if let Some(binding) = colocated_launch(session) {
            ensure!(
                self.args.worker_environment.get("COWBOY_LOGS_MACHINE_ID")
                    == Some(&binding.pending.machine_id),
                "colocated binding names another Machine"
            );
            let configured = self
                .args
                .configured_workspaces
                .as_ref()
                .map(|snapshot| snapshot());
            crate::session_workspace::colocated::verify_colocated_launch(
                &binding,
                &self.args.worktree_root,
                configured.as_deref(),
            )
            .await?;
        }
        self.launch_session_environment(session, provider, &behavior)
            .await
    }

    /// The session environment every launch mode passes to the worker.
    pub(super) async fn launch_session_environment(
        &self,
        session: &StartSession,
        provider: &Option<ProviderLaunchContext>,
        behavior: &ProviderBehaviorContract,
    ) -> Result<Vec<(&'static str, String)>> {
        let mut session_environment =
            session_context_environment(session, &behavior.configuration)?;
        // Local parents run their tools in this worker's process tree. Remote
        // parents receive the context from their target keeper instead, and
        // managed children never receive one: delegation is not recursive.
        if uses_native_workspace(session)
            && !session.system
            && let Some(path) = self.args.call_context_root.as_deref().and_then(|root| {
                crate::managed_calls::host::context_file(root, &session.session_id)
            })
        {
            session_environment.push((
                crate::execution_protocol::CALL_CONTEXT_ENV,
                path.display().to_string(),
            ));
        }
        if let Some(value) = self.launch_extensions_environment(session).await? {
            session_environment.push((crate::machine_plugins::SESSION_EXTENSIONS_ENV, value));
        }
        if let Some(provider) = &provider {
            session_environment.push((
                "COWBOY_PROVIDER_PACKAGE_PATH",
                provider.package_path.display().to_string(),
            ));
            session_environment.push(("COWBOY_PROVIDER_ENTRYPOINT", provider.command.clone()));
            if let Some(home) = &provider.home {
                session_environment.push(("HOME", home.display().to_string()));
            }
            if session.execution_binding.is_some()
                && session.provider == "antigravity"
                && colocated_launch(session).is_none()
            {
                session_environment.push((
                    crate::execution_relay::EXECUTION_LEDGER_ENV,
                    self.execution_ledger(&session.session_id)?
                        .display()
                        .to_string(),
                ));
            }
        }
        Ok(session_environment)
    }

    /// The durable ledger of a sandboxed session's execution binding. It
    /// lives under the Machine state root, keyed by Session, so the session's
    /// uncertain effect survives a dead worker or a reboot; processes are
    /// never inherited (design "Revision 5 simplification").
    fn execution_ledger(&self, session_id: &str) -> Result<PathBuf> {
        let root = self
            .args
            .call_context_root
            .as_deref()
            .context("a sandboxed execution binding needs the Machine state root")?;
        let path = crate::execution_relay::execution_ledger_file(root, session_id)
            .context("invalid session id for an execution ledger")?;
        let directory = path.parent().context("execution ledger has no directory")?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        Ok(path)
    }

    /// A registered nonterminal peer satisfies a racing Ensure. The lifecycle
    /// gate spans both adoption and registration; do not signal its group.
    fn direct_launch_attached(&self, session: &str) -> bool {
        self.workers.lock().get(session).is_some_and(|worker| {
            !matches!(
                worker.snapshot.state,
                WorkerState::Exited | WorkerState::Crashed
            )
        })
    }

    pub(super) async fn settle_direct_launch_result(
        &self,
        session: &str,
        result: Result<()>,
    ) -> Result<()> {
        if result
            .as_ref()
            .is_err_and(|error| error.is::<DirectLaunchContended>())
        {
            let gate = self.session_lifecycle_gate(session);
            let _guard = gate.lock().await;
            if let Some(snapshot) = self
                .workers
                .lock()
                .get(session)
                .map(|worker| worker.snapshot.clone())
                && !matches!(snapshot.state, WorkerState::Exited | WorkerState::Crashed)
            {
                self.session_states
                    .lock()
                    .insert(session.into(), snapshot.state);
                return Ok(());
            }
        }
        result
    }

    async fn signal_direct_launch_predecessor(
        &self,
        session: &str,
        pid: u32,
        signal: rustix::process::Signal,
    ) -> Result<()> {
        let gate = self.session_lifecycle_gate(session);
        let _guard = gate.lock().await;
        if self.direct_launch_attached(session) {
            return Err(DirectLaunchContended.into());
        }
        if let Err(error) = signal_direct_worker(&self.direct_worker_pids, session, pid, signal) {
            tracing::warn!(session, pid, %error, "direct launch predecessor signal failed");
        }
        Ok(())
    }

    /// A Direct launch waits until the previous worker for this session has
    /// no live process owner. Unlike an explicit stop, a racing reconnect
    /// satisfies the launch rather than authorizing termination.
    pub(super) async fn await_previous_direct_worker(&self, session: &StartSession) -> Result<()> {
        let id = &session.session_id;
        {
            let gate = self.session_lifecycle_gate(id);
            let _guard = gate.lock().await;
            if self.direct_launch_attached(id) {
                return Err(DirectLaunchContended.into());
            }
        }
        let workers = &self.direct_worker_pids;
        let existing_pid = workers.lock().get(id).copied();
        if let Some(pid) = existing_pid
            && !wait_for_direct_worker_exit(workers, id, pid, DIRECT_WORKER_GRACEFUL_STOP_TIMEOUT)
                .await
        {
            self.signal_direct_launch_predecessor(id, pid, rustix::process::Signal::TERM)
                .await?;
            if !wait_for_direct_worker_exit(workers, id, pid, DIRECT_WORKER_TERM_TIMEOUT).await {
                self.signal_direct_launch_predecessor(id, pid, rustix::process::Signal::KILL)
                    .await?;
                ensure!(
                    wait_for_direct_worker_exit(workers, id, pid, DIRECT_WORKER_KILL_TIMEOUT).await,
                    "previous direct worker {id} pid {pid} did not exit before replacement"
                );
            }
        }
        if workers.lock().contains_key(id) {
            return Err(DirectLaunchContended.into());
        }
        Ok(())
    }
}

/// Probe the exact (possibly retained) worker executable, not this broker's
/// version. Cache results per immutable generation path.
async fn worker_accepts_argument(worker: &Path, name: &str) -> Result<bool> {
    static HELP: std::sync::LazyLock<Mutex<HashMap<PathBuf, String>>> =
        std::sync::LazyLock::new(Default::default);
    if worker.starts_with("/nix/store")
        && let Some(help) = HELP.lock().get(worker)
    {
        return Ok(help.split_ascii_whitespace().any(|arg| arg == name));
    }
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new(worker)
            .arg("--help")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("worker capability probe timed out")??;
    let help = if output.status.success() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::new()
    };
    let accepted = help.split_ascii_whitespace().any(|arg| arg == name);
    if worker.starts_with("/nix/store") {
        HELP.lock().insert(worker.to_path_buf(), help);
    }
    Ok(accepted)
}

/// A retained worker may predate the typed launch argument. It must not run
/// ordinary interactive arguments for a declaration that selected a profile.
async fn ensure_worker_accepts_delegation_launch(worker: &Path) -> Result<()> {
    ensure!(
        worker_accepts_argument(worker, "--delegation-launch").await?,
        "this Machine's worker generation does not support signed delegation launches"
    );
    Ok(())
}

async fn push_initial_config_preferences_arg(
    command: &mut Command,
    worker: &Path,
    session: &StartSession,
) {
    if session.system
        || session
            .execution_binding
            .as_ref()
            .is_some_and(|binding| binding.managed().is_some())
    {
        return;
    }
    if let Some(json) = session
        .initial_config_preferences
        .as_ref()
        .and_then(crate::runtime_wire::initial_config_preferences_json)
        && worker_accepts_argument(worker, "--initial-config-preferences")
            .await
            .unwrap_or(false)
    {
        command.arg("--initial-config-preferences").arg(json);
    }
}

impl Broker {
    fn delegation_launch_changed(&self, session: &StartSession) -> bool {
        let previous = self.sessions.lock().get(&session.session_id).cloned();
        let worker = self
            .workers
            .lock()
            .get(&session.session_id)
            .and_then(|worker| worker.snapshot.launch.clone());
        previous
            .as_ref()
            .into_iter()
            .chain(worker.as_ref())
            .any(|launch| launch.delegation_launch != session.delegation_launch)
    }

    pub(super) fn launch_adoption_changed(&self, session: &StartSession) -> bool {
        self.mcp_launch_adoption_changed(session) || self.delegation_launch_changed(session)
    }

    pub(super) fn redeclare_reset_fenced_with_launch(
        &self,
        session: &StartSession,
        ensure_seq: Option<u64>,
    ) -> bool {
        !self.delegation_launch_changed(session) && self.redeclare_reset_fenced(session, ensure_seq)
    }
}

pub(super) fn same_placement(old: &StartSession, session: &StartSession) -> bool {
    super::mcp_launch::same_placement(old, session)
        && old.delegation_launch == session.delegation_launch
}

pub(super) fn snapshot_matches_retained_launch(
    previous: &StartSession,
    incoming: Option<&StartSession>,
) -> bool {
    incoming.map_or_else(
        || {
            !crate::machine_floor::required(&previous.provider)
                && !super::mcp_launch::requires_launch(previous)
                && previous.delegation_launch.is_none()
        },
        |launch| {
            previous.agent_no.unwrap_or(1) == launch.agent_no.unwrap_or(1)
                && previous.provider == launch.provider
                && (!crate::machine_floor::required(&previous.provider)
                    || (previous.provider_generation_digest == launch.provider_generation_digest
                        && previous.provider_version == launch.provider_version
                        && previous.account_scope == launch.account_scope
                        && previous.provider_auth_generation == launch.provider_auth_generation
                        && previous.provider_credential_auth_generation
                            == launch.provider_credential_auth_generation
                        && (previous.provider_behavior.is_none()
                            || previous.provider_behavior == launch.provider_behavior)))
                && previous.provider_account_id == launch.provider_account_id
                && super::mcp_launch::binding_matches(previous, launch)
                && previous.delegation_launch == launch.delegation_launch
        },
    )
}

pub(super) fn snapshot_matches_declaration(
    declared: &StartSession,
    incoming: Option<&StartSession>,
) -> bool {
    declared.execution_binding.as_ref()
        == incoming.and_then(|launch| launch.execution_binding.as_ref())
        && snapshot_matches_retained_launch(declared, incoming)
        && incoming.is_none_or(|launch| {
            launch.provider == declared.provider
                && launch.cwd == declared.cwd
                && launch.system == declared.system
        })
}

pub(super) fn uses_native_workspace(session: &StartSession) -> bool {
    session.execution_binding.is_none() || colocated_launch(session).is_some()
}

/// Recognize only a finalized, ordinary Antigravity declaration. Pending or
/// malformed records must never become an unbound (local) session.
pub(super) fn colocated_launch(
    session: &StartSession,
) -> Option<crate::execution_environment::ColocatedBindingV1> {
    session
        .execution_binding
        .as_ref()?
        .colocated()
        .filter(|binding| {
            binding.accepts_launch(
                &session.provider,
                &session.session_id,
                &session.provider_account_id,
                &session.cwd,
            ) && !session.provider_version.is_empty()
                && !session.provider_generation_digest.is_empty()
                && session
                    .provider_auth_generation
                    .is_some_and(|generation| generation > 0)
                && !session.system
                && session.native_fork.is_none()
                && session.subagent_policy.is_none()
                && session.swarm_policy.is_none()
                && session.workflow_agent_policy.is_none()
        })
}

pub(super) fn invalid_execution_binding(session: &StartSession) -> bool {
    session.execution_binding.as_ref().is_some_and(|binding| {
        if binding.is_colocated() {
            return colocated_launch(session).is_none();
        }
        binding.decode().is_err()
            && binding.managed_child().is_none()
            && binding
                .automation_run()
                .is_none_or(|run| run.validate().is_err())
    })
}

fn validate_colocated_launch(
    session: &StartSession,
    provider: Option<&ProviderLaunchContext>,
) -> Result<()> {
    ensure!(
        colocated_launch(session).is_some(),
        "colocated_admission_unavailable"
    );
    let installed =
        provider.context("direct-native requires an exact signed Provider generation")?;
    ensure!(
        installed.home.is_some(),
        "direct-native requires a projected account home"
    );
    let package =
        cowboy_provider_sdk::ProviderPackage::from_bytes(&std::fs::read(&installed.package_path)?)?;
    ensure!(
        package.manifest.id == session.provider
            && crate::execution_environment::supports_direct_native(&package.manifest.runtime),
        "Provider generation has no signed direct-native launch profile"
    );
    if let Some(plan) = &session.mcp_plan {
        plan.validate()?;
        ensure!(
            session.extensions.is_some() && installed.mcp_bindings,
            "MCP launch requires session extensions and a capable signed Provider"
        );
    }
    Ok(())
}

/// The installed generation must match what the session declared, and a
/// managed child or execution binding must be launchable by it.
pub(super) fn validate_launch_placement(
    session: &StartSession,
    provider: &Option<ProviderLaunchContext>,
    behavior: &ProviderBehaviorContract,
) -> Result<()> {
    validate_delegation_launch(session, provider.as_ref())?;
    if let (Some(declared), Some(installed)) =
        (session.provider_behavior.as_ref(), provider.as_ref())
    {
        ensure!(
            declared == &installed.behavior,
            "session Provider behavior does not match the installed generation"
        );
    }
    let colocated = session
        .execution_binding
        .as_ref()
        .is_some_and(|binding| binding.is_colocated());
    // The split validator requires a keeper-backed BindingV1. The direct-native
    // validator below instead checks the finalized colocated declaration and
    // its signed MCP capability, without an execution keeper.
    if !colocated {
        super::mcp_launch::validate(session, provider.as_ref())?;
    }
    if let Some(installed) = &provider {
        ensure!(
            session.provider_version == installed.version,
            "session Provider version does not match the installed generation"
        );
    }
    if colocated {
        return validate_colocated_launch(session, provider.as_ref());
    }
    let managed_child = session
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.managed_child());
    let automation_run = session
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.automation_run());
    if let Some(binding) = &session.execution_binding
        && binding
            .record()
            .get("phase")
            .and_then(serde_json::Value::as_str)
            == Some(crate::execution_environment::AUTOMATION_RUN_BINDING_PHASE)
        && automation_run.is_none()
    {
        anyhow::bail!("malformed automation_run execution binding");
    }
    if let Some(child) = &managed_child {
        ensure!(
            child.session_id == session.session_id && child.cwd == session.cwd,
            "managed child placement mismatch"
        );
        let installed = provider
            .as_ref()
            .context("managed child requires an exact Provider generation")?;
        let bytes = std::fs::read(&installed.package_path)?;
        let package = cowboy_provider_sdk::ProviderPackage::from_bytes(&bytes)?;
        package
            .manifest
            .runtime
            .launch_arguments(Some(child.profile))?;
    }
    if let Some(auto) = &automation_run {
        auto.validate().map_err(anyhow::Error::msg)?;
        ensure!(
            auto.session_id == session.session_id && auto.cwd == session.cwd,
            "automation run placement mismatch"
        );
        ensure!(
            !session.provider_generation_digest.is_empty()
                && auto.provider_generation_digest == session.provider_generation_digest,
            "automation run Provider generation digest mismatch"
        );
        let installed = provider
            .as_ref()
            .context("automation run requires an exact signed Provider generation")?;
        let bytes = std::fs::read(&installed.package_path)?;
        let package = cowboy_provider_sdk::ProviderPackage::from_bytes(&bytes)?;
        package
            .manifest
            .runtime
            .automation_launch_arguments(auto.profile)?;
    }
    if let Some(binding) = &session.execution_binding
        && managed_child.is_none()
        && automation_run.is_none()
    {
        let binding = binding.decode().map_err(anyhow::Error::msg)?;
        if let Some(managed) = &binding.managed {
            // A remote managed child launches only its signed profile.
            ensure!(
                binding.workspace.worktree_id == session.session_id,
                "managed child placement mismatch"
            );
            let installed = provider
                .as_ref()
                .context("managed child requires an exact Provider generation")?;
            let bytes = std::fs::read(&installed.package_path)?;
            let package = cowboy_provider_sdk::ProviderPackage::from_bytes(&bytes)?;
            package
                .manifest
                .runtime
                .launch_arguments(Some(managed.profile))?;
        }
        ensure!(
            behavior
                .execution
                .as_ref()
                .is_some_and(|execution| execution.accepts(
                    binding.environment.protocol,
                    &binding.environment.executor_digest
                )),
            "Provider has not accepted this exact execution component"
        );
        ensure!(
            binding.runtime.cwd == session.cwd
                && provider
                    .as_ref()
                    .is_some_and(|provider| provider.execution_jsonrpc),
            "Provider generation cannot launch this execution binding"
        );
    }
    Ok(())
}

fn validate_delegation_launch(
    session: &StartSession,
    provider: Option<&ProviderLaunchContext>,
) -> Result<()> {
    let Some(launch) = &session.delegation_launch else {
        return Ok(());
    };
    ensure!(
        !session.system
            && session.subagent_policy.is_none()
            && session.swarm_policy.is_none()
            && session.workflow_agent_policy.is_none()
            && session.execution_binding.as_ref().is_none_or(|binding| {
                binding.managed().is_none()
                    && binding.automation_run().is_none()
                    && (!binding.is_colocated() || session.provider == "antigravity")
            }),
        "delegation requires an ordinary session"
    );
    if let Some(config) = &launch.codex {
        ensure!(
            session.provider == "codex",
            "Codex delegation configuration requires the codex Provider"
        );
        config.validate(crate::runtime_wire::delegation_goal::MAX_GOAL_TOKEN_BUDGET)?;
    }
    let installed = provider.context("delegation requires an exact signed Provider generation")?;
    let bytes = std::fs::read(&installed.package_path)?;
    let package = cowboy_provider_sdk::ProviderPackage::from_bytes(&bytes)?;
    package
        .manifest
        .runtime
        .delegation_launch_arguments(launch.profile)?;
    Ok(())
}

#[cfg(test)]
fn colocated_antigravity_session() -> StartSession {
    let pending: crate::execution_environment::ColocatedPendingV1 =
        serde_json::from_value(serde_json::json!({
            "schema": 1,
            "phase": "colocated_pending_v1",
            "preparation_id": "prepare-1",
            "session_id": "sess-colocated-1",
            "machine_id": "hawk",
            "workspace_id": "repo",
            "source_path": "/source/repo",
            "account_id": "5f5f8e08-c104-4982-be58-717f0be79f01"
        }))
        .unwrap();
    let binding = pending
        .finalize(
            crate::execution_environment::WorkspaceLocation {
                id: "repo".into(),
                worktree_id: "sess-colocated-1".into(),
                source_path: "/source/repo".into(),
                cwd: "/worktrees/sess-colocated-1".into(),
            },
            "incarnation-1".into(),
        )
        .unwrap();
    let mut session: StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "sess-colocated-1",
        "provider": "antigravity",
        "provider_account_id": "5f5f8e08-c104-4982-be58-717f0be79f01",
        "provider_version": "0.2.77",
        "provider_generation_digest": "sha256:abc",
        "provider_auth_generation": 1,
        "cwd": "/worktrees/sess-colocated-1",
        "generation": "worker-gen-1"
    }))
    .unwrap();
    session.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
        serde_json::to_value(binding).unwrap(),
    ));
    session
}

#[cfg(test)]
mod delegation_launch_tests {
    use super::*;
    use cowboy_provider_sdk::{
        DelegationRuntimeProfile, ManagedLaunchProfile, RuntimeValue, StandardProviderSource,
        build_package,
    };
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn delegation_requires_the_installed_signed_profile() {
        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../../plugins/codex/provider.json")).unwrap();
        let mut manifest = source.compile().unwrap();
        manifest.runtime.delegation_profiles.clear();
        let legacy = build_package(manifest.clone()).unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("provider.json");
        std::fs::write(&path, legacy.canonical_bytes().unwrap()).unwrap();
        let mut session: StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"delegate","provider":"codex","cwd":"/work","generation":"fixture",
            "provider_version":legacy.manifest.version,"provider_generation_digest":"signed",
            "delegation_launch":{"profile":"executor_v1","codex":{"web_search":"cached"}}
        }))
        .unwrap();
        let installed = ProviderLaunchContext {
            package_path: path.clone(),
            command: "/bin/false".into(),
            version: session.provider_version.clone(),
            behavior: legacy.manifest.runtime.behavior.clone(),
            environment: Default::default(),
            remove_environment: Default::default(),
            remove_environment_prefixes: Default::default(),
            home: None,
            execution_jsonrpc: false,
            mcp_bindings: false,
            network: None,
            managed_continue_profiles: Default::default(),
            portable_auth_evidence: None,
            native_donor_auth_evidence: None,
        };
        assert!(validate_delegation_launch(&session, None).is_err());
        assert!(
            validate_delegation_launch(&session, Some(&installed))
                .unwrap_err()
                .to_string()
                .contains("signed delegation profile")
        );
        manifest.runtime.delegation_profiles.insert(
            DelegationRuntimeProfile::ExecutorV1,
            ManagedLaunchProfile {
                arguments: vec![RuntimeValue::Literal("--executor".into())],
            },
        );
        let package = build_package(manifest).unwrap();
        std::fs::write(&path, package.canonical_bytes().unwrap()).unwrap();
        validate_delegation_launch(&session, Some(&installed)).unwrap();
        session
            .delegation_launch
            .as_mut()
            .unwrap()
            .codex
            .as_mut()
            .unwrap()
            .goal_token_budget = Some(0);
        assert!(validate_delegation_launch(&session, Some(&installed)).is_err());
        session.delegation_launch = None;
        validate_delegation_launch(&session, None).unwrap();
    }

    #[test]
    fn colocated_and_split_antigravity_delegations_require_a_signed_ordinary_launch() {
        use crate::execution_environment::{ExecutionBinding, SPLIT_EXECUTION_ARGUMENT};
        use serde_json::json;

        let source: StandardProviderSource = serde_json::from_str(include_str!(
            "../../../../plugins/antigravity/provider.json"
        ))
        .unwrap();
        let mut manifest = source.compile().unwrap();
        manifest.runtime.delegation_profiles.clear();
        let legacy = build_package(manifest.clone()).unwrap();
        let root = tempfile::tempdir().unwrap();
        let package_path = root.path().join("provider.json");
        std::fs::write(&package_path, legacy.canonical_bytes().unwrap()).unwrap();
        let installed = ProviderLaunchContext {
            package_path,
            command: "/local/bin/agy".into(),
            version: legacy.manifest.version.clone(),
            behavior: legacy.manifest.runtime.behavior.clone(),
            environment: Default::default(),
            remove_environment: Default::default(),
            remove_environment_prefixes: Default::default(),
            home: Some(root.path().into()),
            execution_jsonrpc: true,
            mcp_bindings: true,
            network: None,
            managed_continue_profiles: Default::default(),
            portable_auth_evidence: None,
            native_donor_auth_evidence: None,
        };
        let mut colocated = colocated_antigravity_session();
        colocated.provider_version = installed.version.clone();
        colocated.delegation_launch = Some(crate::runtime_wire::DelegationLaunchSpec {
            profile: DelegationRuntimeProfile::ExecutorV1,
            codex: None,
        });
        assert!(colocated_launch(&colocated).is_some());
        let mut split = colocated.clone();
        let binding = crate::execution_environment::fixture();
        split.cwd = binding.decode().unwrap().runtime.cwd;
        split.execution_binding = Some(binding);
        let validate =
            |session: &StartSession| validate_delegation_launch(session, Some(&installed));
        for session in [&colocated, &split] {
            assert!(
                validate(session)
                    .unwrap_err()
                    .to_string()
                    .contains("signed delegation profile")
            );
        }
        manifest.runtime.delegation_profiles.insert(
            DelegationRuntimeProfile::ExecutorV1,
            ManagedLaunchProfile {
                arguments: [
                    "acp",
                    SPLIT_EXECUTION_ARGUMENT,
                    "--disable-telemetry",
                    "--cowboy-delegation-profile=executor-v1",
                ]
                .into_iter()
                .map(|arg| RuntimeValue::Literal(arg.into()))
                .collect(),
            },
        );
        let current = build_package(manifest).unwrap();
        std::fs::write(&installed.package_path, current.canonical_bytes().unwrap()).unwrap();
        validate_launch_placement(&colocated, &Some(installed.clone()), &installed.behavior)
            .unwrap();
        validate(&split).unwrap();

        for provider in ["codex", "claude-code"] {
            let mut changed = colocated.clone();
            changed.provider = provider.into();
            assert_eq!(
                validate(&changed).unwrap_err().to_string(),
                "delegation requires an ordinary session"
            );
        }
        let mut invalid_config = colocated.clone();
        invalid_config.delegation_launch.as_mut().unwrap().codex = Some(Default::default());
        assert_eq!(
            validate(&invalid_config).unwrap_err().to_string(),
            "Codex delegation configuration requires the codex Provider"
        );
        let mut unbound = split.clone();
        unbound.execution_binding = None;
        for session in [&colocated, &split, &unbound] {
            for (key, value) in [
                ("system", json!(true)),
                (
                    "subagent_policy",
                    json!({
                        "parent_session_id":"parent","enable_write_tools":true,"enable_mcp_tools":true
                    }),
                ),
                (
                    "swarm_policy",
                    json!({
                        "swarm_id":"swarm","coordinator_session_id":"parent","member_id":"member",
                        "member_name":"member","depth":1,"enable_write_tools":true,"enable_mcp_tools":true
                    }),
                ),
                (
                    "workflow_agent_policy",
                    json!({
                        "workflow_id":"workflow","agent_id":"agent","parent_session_id":"parent",
                        "type_name":"executor","enable_write_tools":true,"enable_mcp_tools":true
                    }),
                ),
            ] {
                let mut invalid = serde_json::to_value(session).unwrap();
                invalid[key] = value;
                let invalid: StartSession = serde_json::from_value(invalid).unwrap();
                assert_eq!(
                    validate(&invalid).unwrap_err().to_string(),
                    "delegation requires an ordinary session",
                    "{key}"
                );
            }
        }
        let mut managed = split.clone();
        let mut record = managed.execution_binding.as_ref().unwrap().record().clone();
        record["managed"] = json!({"parent_session_id":"parent","profile":"read_only_v1"});
        let binding = ExecutionBinding::from_record(record);
        assert!(binding.managed().is_some());
        managed.execution_binding = Some(binding);
        assert_eq!(
            validate(&managed).unwrap_err().to_string(),
            "delegation requires an ordinary session"
        );
    }

    #[tokio::test]
    async fn delegation_refuses_a_retained_worker_without_the_cli_argument() {
        let root = tempfile::tempdir().unwrap();
        for (name, supported) in [("retained", false), ("current", true)] {
            let path = root.path().join(name);
            let help = if supported {
                "--delegation-launch <JSON>"
            } else {
                "--mcp-plan <JSON>"
            };
            std::fs::write(&path, format!("#!/bin/sh\necho '{help}'\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                ensure_worker_accepts_delegation_launch(&path).await.is_ok(),
                supported
            );
        }
    }

    #[tokio::test]
    async fn initial_config_preferences_probe_is_best_effort_for_retained_workers() {
        let root = tempfile::tempdir().unwrap();
        let mut session: StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"fixture", "provider":"codex", "cwd":"/tmp", "generation":"gen",
            "initial_config_preferences":{"model":"chosen","enabled":true}
        }))
        .unwrap();
        for (name, supported) in [("retained", false), ("current", true), ("missing", false)] {
            let path = root.path().join(name);
            if name != "missing" {
                let help = if supported {
                    "--initial-config-preferences <JSON>"
                } else {
                    "--delegation-launch <JSON>"
                };
                std::fs::write(&path, format!("#!/bin/sh\necho '{help}'\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let mut command = Command::new(&path);
            push_initial_config_preferences_arg(&mut command, &path, &session).await;
            let arguments: Vec<_> = command.as_std().get_args().collect();
            if supported {
                assert_eq!(arguments.len(), 2);
                assert_eq!(arguments[0], "--initial-config-preferences");
                let decoded: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(arguments[1].to_str().unwrap()).unwrap();
                assert_eq!(Some(decoded), session.initial_config_preferences);
            } else {
                assert!(arguments.is_empty());
            }
        }

        let path = root.path().join("current");
        let preferences = session.initial_config_preferences.take();
        let mut command = Command::new(&path);
        push_initial_config_preferences_arg(&mut command, &path, &session).await;
        session.initial_config_preferences = preferences;
        session.system = true;
        push_initial_config_preferences_arg(&mut command, &path, &session).await;
        session.system = false;
        session.execution_binding = Some(
            crate::execution_environment::ExecutionBinding::from_record(serde_json::json!({
                "schema":1,"phase":"managed_child","session_id":"fixture",
                "parent_session_id":"parent","machine_id":"hawk",
                "workspace_id":"project","cwd":"/tmp","profile":"read_only_v1"
            })),
        );
        push_initial_config_preferences_arg(&mut command, &path, &session).await;
        session.execution_binding = None;
        session.initial_config_preferences.as_mut().unwrap().insert(
            "oversized".to_owned(),
            serde_json::json!(
                "x".repeat(crate::runtime_wire::MAX_INITIAL_CONFIG_PREFERENCES_BYTES)
            ),
        );
        push_initial_config_preferences_arg(&mut command, &path, &session).await;
        assert!(command.as_std().get_args().next().is_none());
    }
}

/// The `systemd-run` property enforcing a signed Provider network policy on
/// the whole worker unit, including the native agent and its MCP children.
pub(super) fn network_property(policy: cowboy_provider_sdk::RuntimeNetworkPolicy) -> &'static str {
    match policy {
        cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1 => {
            "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK"
        }
    }
}

/// Resolve the `systemd-run` network-confinement property for `session`.
///
/// Always applies unit-level `RestrictAddressFamilies=` unless `policy` is
/// `Ipv4OnlyV1`, the session has validated finalized colocated `direct-native`
/// admission (`colocated_launch`), the host explicitly opted into
/// `host_ipv4_only_egress`, and live verification of PID 1's `user-<euid>.slice`
/// cgroup v2 eBPF IPv6 firewall succeeds. Any verification failure fails closed
/// back to unit-level `RestrictAddressFamilies=`.
pub(super) async fn resolve_worker_network_property(
    session: &StartSession,
    policy: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
    host_ipv4_only_egress: Option<&super::host_ipv4_only::HostIpv4OnlyEgressConfig>,
) -> Option<&'static str> {
    resolve_worker_network_property_with(
        session,
        policy,
        host_ipv4_only_egress,
        super::host_ipv4_only::verify_host_cgroup_ipv4_only,
    )
    .await
}

async fn resolve_worker_network_property_with<'a, F, Fut>(
    session: &StartSession,
    policy: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
    host_ipv4_only_egress: Option<&'a super::host_ipv4_only::HostIpv4OnlyEgressConfig>,
    verify: F,
) -> Option<&'static str>
where
    F: FnOnce(&'a super::host_ipv4_only::HostIpv4OnlyEgressConfig) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    let policy = policy?;
    match policy {
        cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1 => {
            let Some(host_config) = host_ipv4_only_egress else {
                return Some(network_property(policy));
            };
            if colocated_launch(session).is_none() {
                return Some(network_property(policy));
            }
            match verify(host_config).await {
                Ok(slice_unit) => {
                    tracing::info!(
                        session = %session.session_id,
                        provider = %session.provider,
                        slice = %slice_unit,
                        "satisfying ipv4_only_v1 via verified host cgroup IPv6 firewall (omitting RestrictAddressFamilies so setuid sudo works)"
                    );
                    None
                }
                Err(error) => {
                    tracing::warn!(
                        session = %session.session_id,
                        provider = %session.provider,
                        %error,
                        "host cgroup IPv6 firewall verification failed; failing closed to unit RestrictAddressFamilies="
                    );
                    Some(network_property(policy))
                }
            }
        }
    }
}

#[cfg(test)]
mod network_policy_tests {
    use super::*;

    #[test]
    fn ipv4_only_policy_excludes_ipv6_sockets() {
        let property =
            super::network_property(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1);
        assert!(property.contains("AF_INET "));
        assert!(!property.contains("AF_INET6"));
    }

    #[tokio::test]
    async fn resolve_network_property_enforces_colocated_admission_and_verifier_result() {
        let policy = Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1);
        let expected = Some(network_property(
            cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1,
        ));
        let host_cfg = super::super::host_ipv4_only::HostIpv4OnlyEgressConfig::new(
            std::path::PathBuf::from("/nonexistent/systemctl"),
        );

        let colocated = colocated_antigravity_session();
        assert!(
            colocated_launch(&colocated).is_some(),
            "test fixture must satisfy finalized colocated admission"
        );

        // 1. Without host opt-in -> always unit RestrictAddressFamilies=
        assert_eq!(
            resolve_worker_network_property_with(&colocated, policy, None, |_| async {
                panic!("verifier must not run without host opt-in")
            })
            .await,
            expected
        );

        // 2. With host opt-in + passing verifier -> omit RestrictAddressFamilies=
        assert_eq!(
            resolve_worker_network_property_with(&colocated, policy, Some(&host_cfg), |_| async {
                Ok("user-1000.slice".to_owned())
            })
            .await,
            None
        );

        // 3. With host opt-in + failing verifier -> fail closed to RestrictAddressFamilies=
        assert_eq!(
            resolve_worker_network_property_with(&colocated, policy, Some(&host_cfg), |_| async {
                anyhow::bail!("simulated BPF check failure")
            })
            .await,
            expected
        );

        // 4. Real verifier against nonexistent systemctl also fails closed
        assert_eq!(
            resolve_worker_network_property(&colocated, policy, Some(&host_cfg)).await,
            expected
        );

        // 5. Unbound session -> verifier must not run; always unit RestrictAddressFamilies=
        let mut unbound = colocated_antigravity_session();
        unbound.execution_binding = None;
        assert!(colocated_launch(&unbound).is_none());
        assert_eq!(
            resolve_worker_network_property_with(&unbound, policy, Some(&host_cfg), |_| async {
                panic!("verifier must not run for unbound session")
            })
            .await,
            expected
        );

        // 6. System session -> verifier must not run; always unit RestrictAddressFamilies=
        let mut system_session = colocated_antigravity_session();
        system_session.system = true;
        assert!(colocated_launch(&system_session).is_none());
        assert_eq!(
            resolve_worker_network_property_with(
                &system_session,
                policy,
                Some(&host_cfg),
                |_| async { panic!("verifier must not run for system session") }
            )
            .await,
            expected
        );
    }
}

/// Whether launching `session` requires a worker that binds `managed_session_id`
/// in the account-sandbox execution descriptor (`--check-capability managed-resume-v1`).
/// Only signed managed profiles declaring `--cowboy-managed-continue=v1` require it;
/// Codex and Claude managed children resume natively on retained workers.
pub(super) fn requires_managed_resume_worker(
    session: &StartSession,
    managed_continue_profiles: Option<&BTreeSet<cowboy_provider_sdk::ManagedRuntimeProfile>>,
) -> bool {
    if !session
        .agent_session_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty())
    {
        return false;
    }
    let Some(profile) = session.execution_binding.as_ref().and_then(|binding| {
        binding
            .managed_child()
            .map(|child| child.profile)
            .or_else(|| {
                binding
                    .decode()
                    .ok()
                    .and_then(|decoded| decoded.managed.map(|managed| managed.profile))
            })
    }) else {
        return false;
    };
    managed_continue_profiles.is_some_and(|profiles| profiles.contains(&profile))
}

#[cfg(test)]
mod managed_resume_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn managed_session(provider: &str) -> StartSession {
        let mut session: StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "child-1",
            "provider": provider,
            "cwd": "/work",
            "generation": "gen-1",
            "agent_session_id": "native-1",
        }))
        .unwrap();
        let record = serde_json::to_value(crate::execution_environment::ManagedChildV1 {
            schema: 1,
            phase: "managed_child".into(),
            session_id: "child-1".into(),
            parent_session_id: "parent-1".into(),
            machine_id: "hawk".into(),
            workspace_id: "w".into(),
            cwd: "/work".into(),
            profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        })
        .unwrap();
        session.execution_binding = Some(
            crate::execution_environment::ExecutionBinding::from_record(record),
        );
        session
    }

    #[tokio::test]
    async fn codex_and_claude_managed_continuations_remain_compatible_with_retained_workers() {
        let root = tempfile::tempdir().unwrap();
        let retained = root.path().join("retained-worker");
        std::fs::write(&retained, "#!/bin/sh\nexit 2\n").unwrap();
        std::fs::set_permissions(&retained, std::fs::Permissions::from_mode(0o755)).unwrap();

        let empty_profiles = BTreeSet::new();
        for provider in ["codex", "claude-code"] {
            let session = managed_session(provider);
            assert!(
                !requires_managed_resume_worker(&session, Some(&empty_profiles)),
                "{provider} must not require managed-resume-v1 probe on retained workers"
            );
        }

        let agy_session = managed_session("antigravity");
        let agy_profiles: BTreeSet<_> = [cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1]
            .into_iter()
            .collect();
        assert!(requires_managed_resume_worker(
            &agy_session,
            Some(&agy_profiles)
        ));
        assert!(
            super::super::mcp_launch::ensure_worker_supports_managed_resume(&retained)
                .await
                .is_err()
        );
    }
}

#[cfg(test)]
#[test]
fn colocated_native_launch_accepts_only_finalized_matching_antigravity_declarations() {
    let pending: crate::execution_environment::ColocatedPendingV1 =
        serde_json::from_value(serde_json::json!({
            "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prepare",
            "session_id": "s", "machine_id": "hawk", "workspace_id": "repo",
            "source_path": "/source/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
        }))
        .unwrap();
    let mut session: StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "s", "provider": "antigravity", "provider_version": "1.0.0",
        "provider_generation_digest": "signed", "provider_auth_generation": 1,
        "provider_account_id": pending.account_id, "cwd": "/source/repo",
        "generation": "worker", "execution_binding": pending,
        "mcp_plan": {"schema":1,"command":"/local/bin/cowboy","bindings":[{"name":"suger","descriptor":"/private/suger.json"}]},
        "extensions": {"schema":1,"memory_tools":true,"memory_recall":false}
    }))
    .unwrap();
    assert!(invalid_execution_binding(&session));
    let binding = pending
        .finalize(
            crate::execution_environment::WorkspaceLocation {
                id: "repo".into(),
                worktree_id: "s".into(),
                source_path: "/source/repo".into(),
                cwd: "/worktrees/s".into(),
            },
            "incarnation".into(),
        )
        .unwrap();
    session.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
        serde_json::to_value(binding).unwrap(),
    ));
    assert!(invalid_execution_binding(&session));
    session.cwd = "/worktrees/s".into();
    assert!(!invalid_execution_binding(&session));
    assert!(validate_colocated_launch(&session, None).is_err());
    for fault in ["account", "system", "fork", "subagent", "swarm", "workflow"] {
        let mut changed = session.clone();
        match fault {
            "account" => changed.provider_account_id = Default::default(),
            "system" => changed.system = true,
            "fork" => {
                changed.native_fork = Some(Box::new(crate::runtime_wire::NativeFork {
                    agent_session_id: "native-parent".into(),
                    message_id: None,
                }))
            }
            "subagent" => {
                changed.subagent_policy = Some(crate::runtime_wire::SubagentLaunchPolicy {
                    parent_session_id: "parent".into(),
                    enable_write_tools: true,
                    enable_mcp_tools: true,
                })
            }
            "swarm" => {
                changed.swarm_policy = Some(Box::new(crate::runtime_wire::SwarmLaunchPolicy {
                    swarm_id: "swarm".into(),
                    coordinator_session_id: "parent".into(),
                    member_id: "member".into(),
                    member_name: "member".into(),
                    depth: 1,
                    enable_write_tools: true,
                    enable_mcp_tools: true,
                }))
            }
            "workflow" => {
                changed.workflow_agent_policy =
                    Some(Box::new(crate::runtime_wire::WorkflowAgentLaunchPolicy {
                        workflow_id: "workflow".into(),
                        agent_id: "agent".into(),
                        parent_session_id: "parent".into(),
                        role: None,
                        type_name: "executor".into(),
                        enable_write_tools: true,
                        enable_mcp_tools: true,
                        system_prompt: None,
                    }))
            }
            _ => unreachable!(),
        }
        assert!(invalid_execution_binding(&changed), "{fault}");
    }
    let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(include_str!(
        "../../../../plugins/antigravity/provider.json"
    ))
    .unwrap();
    let mut manifest = source.compile().unwrap();
    assert!(crate::execution_environment::supports_direct_native(
        &manifest.runtime
    ));
    let package = cowboy_provider_sdk::build_package(manifest.clone()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let package_path = root.path().join("provider.json");
    std::fs::write(&package_path, package.canonical_bytes().unwrap()).unwrap();
    let behavior = package.manifest.runtime.behavior.clone();
    session.provider_version = package.manifest.version.clone();
    let installed = ProviderLaunchContext {
        package_path,
        command: "/local/bin/agy".into(),
        version: session.provider_version.clone(),
        behavior: behavior.clone(),
        environment: Default::default(),
        remove_environment: Default::default(),
        remove_environment_prefixes: Default::default(),
        home: Some(root.path().into()),
        execution_jsonrpc: false, // direct native requires no keeper
        mcp_bindings: true,
        network: None,
        managed_continue_profiles: Default::default(),
        portable_auth_evidence: None,
        native_donor_auth_evidence: None,
    };
    assert!(validate_launch_placement(&session, &Some(installed.clone()), &behavior).is_ok());
    let mut incapable = installed.clone();
    incapable.mcp_bindings = false;
    assert!(validate_launch_placement(&session, &Some(incapable), &behavior).is_err());
    let mut changed = session.clone();
    changed.extensions = None;
    assert!(validate_launch_placement(&changed, &Some(installed.clone()), &behavior).is_err());
    changed = session.clone();
    changed.mcp_plan.as_mut().unwrap().command = "relative/cowboy".into();
    assert!(validate_launch_placement(&changed, &Some(installed), &behavior).is_err());
    manifest
        .runtime
        .environment
        .remove(crate::execution_environment::DIRECT_NATIVE_ARGUMENT_ENV);
    assert!(!crate::execution_environment::supports_direct_native(
        &manifest.runtime
    ));
    session.provider = "claude-code".into();
    assert!(invalid_execution_binding(&session));
}

#[cfg(test)]
#[tokio::test]
async fn colocated_in_place_broker_launch_rechecks_registry_and_permanent_deletion_keeps_source() {
    use crate::execution_environment::{
        ColocatedPendingV1, ColocatedWorkspaceMode, ExecutionBinding,
    };
    use crate::machine_protocol::{MachineWorkspace, colocated::Outcome};
    use crate::session_workspace::{WorktreeRoots, colocated::prepare_colocated_with_in_place};

    let root = tempfile::tempdir().unwrap();
    let source = root.path().canonicalize().unwrap().join("project");
    std::fs::create_dir_all(source.join("target")).unwrap();
    // Even marked Cargo caches in the shared source are not owned by a
    // colocated Session's deletion cleanup.
    std::fs::write(source.join("target/.rustc_info.json"), b"{}").unwrap();
    std::fs::write(
        source.join("target/CACHEDIR.TAG"),
        b"Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    std::fs::write(source.join("shared.txt"), b"keep").unwrap();
    let roots = WorktreeRoots::single(root.path().join("worktrees"));
    let workspace = MachineWorkspace {
        id: "project".into(),
        display_name: "Project".into(),
        canonical_path: source.to_str().unwrap().into(),
    };
    let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep",
        "session_id": "in-place", "machine_id": "hawk", "workspace_id": "project",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
    }))
    .unwrap();
    let Outcome::Prepared {
        workspace: location,
        worktree_incarnation,
        mode: ColocatedWorkspaceMode::InPlaceNonGit,
    } = prepare_colocated_with_in_place(&pending, &roots, std::slice::from_ref(&workspace), true)
        .await
    else {
        panic!("expected attested in-place workspace");
    };
    let binding = pending
        .finalize_with_mode(
            location,
            worktree_incarnation,
            ColocatedWorkspaceMode::InPlaceNonGit,
        )
        .unwrap();
    let provider_source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
        include_str!("../../../../plugins/antigravity/provider.json"),
    )
    .unwrap();
    let package = cowboy_provider_sdk::build_package(provider_source.compile().unwrap()).unwrap();
    let package_path = root.path().join("provider.json");
    std::fs::write(&package_path, package.canonical_bytes().unwrap()).unwrap();
    let behavior = package.manifest.runtime.behavior.clone();
    let session: StartSession = serde_json::from_value(serde_json::json!({
        "session_id": pending.session_id, "provider": "antigravity", "provider_version": package.manifest.version,
        "provider_generation_digest": "signed", "provider_auth_generation": 1,
        "provider_account_id": pending.account_id, "cwd": pending.source_path,
        "generation": "worker", "execution_binding": binding
    })).unwrap();
    let installed = Some(ProviderLaunchContext {
        package_path,
        command: "/local/bin/agy".into(),
        version: session.provider_version.clone(),
        behavior,
        environment: Default::default(),
        remove_environment: Default::default(),
        remove_environment_prefixes: Default::default(),
        home: Some(root.path().into()),
        execution_jsonrpc: false,
        mcp_bindings: true,
        network: None,
        managed_continue_profiles: Default::default(),
        portable_auth_evidence: None,
        native_donor_auth_evidence: None,
    });
    let registry = Arc::new(Mutex::new(vec![workspace.clone()]));
    let broker = Arc::new(Broker::new(MachineBrokerArgs {
        socket: root.path().join("broker.sock"),
        worker_command: PathBuf::from("/bin/false"),
        desired_generation: "worker".into(),
        spawn_mode: SpawnMode::Direct,
        worker_environment: BTreeMap::from([("COWBOY_LOGS_MACHINE_ID".into(), "hawk".into())]),
        provider_store: Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                &root.path().join("plugins"),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        ),
        worktree_root: roots.clone(),
        configured_workspaces: Some(Arc::new({
            let registry = registry.clone();
            move || registry.lock().clone()
        })),
        worker_ready_timeout: Duration::from_secs(2),
        call_context_root: None,
        memory_relay: None,
        host_ipv4_only_egress: None,
    }));
    let unavailable = Broker::new(MachineBrokerArgs {
        configured_workspaces: None,
        ..broker.args.clone()
    });
    assert!(
        unavailable
            .prepare_launch_environment(&session, &installed)
            .await
            .is_err()
    );
    assert!(uses_native_workspace(&session));
    let environment = broker
        .prepare_launch_environment(&session, &installed)
        .await
        .unwrap();
    assert!(
        !environment
            .iter()
            .any(|(key, _)| *key == crate::execution_relay::EXECUTION_LEDGER_ENV)
    );

    registry.lock().clear();
    assert!(
        broker
            .prepare_launch_environment(&session, &installed)
            .await
            .is_err()
    );
    registry.lock().push(workspace);
    assert!(
        broker
            .prepare_launch_environment(&session, &installed)
            .await
            .is_ok()
    );
    let mut wrong = session.clone();
    wrong.cwd = "/worktrees/in-place".into();
    assert!(
        broker
            .prepare_launch_environment(&wrong, &installed)
            .await
            .is_err()
    );
    let mut malformed = serde_json::to_value(binding).unwrap();
    malformed["mode"] = serde_json::json!("worktree");
    wrong = session.clone();
    wrong.execution_binding = Some(ExecutionBinding::from_record(malformed));
    assert!(
        broker
            .prepare_launch_environment(&wrong, &installed)
            .await
            .is_err()
    );

    let marker = roots.primary().join(".colocated-in-place/in-place.json");
    assert!(marker.is_file());
    broker
        .sessions
        .lock()
        .insert(session.session_id.clone(), session.clone());
    broker
        .handle_owner_stop(session.session_id.clone(), "delete".into())
        .await;
    assert!(
        broker
            .permanently_deleted_sessions
            .lock()
            .contains(&session.session_id)
    );
    assert!(!marker.exists());
    assert!(broker.deleted_session_workspaces.lock().is_empty());
    assert_eq!(std::fs::read(source.join("shared.txt")).unwrap(), b"keep");
    assert!(source.join("target/.rustc_info.json").is_file());
    assert!(source.join("target/CACHEDIR.TAG").is_file());
    assert!(
        broker
            .prepare_launch_environment(&session, &installed)
            .await
            .is_err()
    );
}

async fn ensure_backend_worker(worker: &Path) -> Result<()> {
    ensure!(
        worker_accepts_argument(worker, "--backend-id").await?,
        "retained worker lacks Backend selection"
    );
    let probe = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new(worker)
            .args(["--check-capability", "backend-launch-v1"])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("scope probe timed out")??;
    ensure!(
        probe.status.success(),
        "retained worker lacks authenticated launch scope"
    );
    Ok(())
}

impl Broker {
    pub(super) async fn check_backend_worker(&self, session: &StartSession) -> Result<()> {
        if session.account_scope.is_none() {
            return Ok(());
        }
        let worker = self
            .generation_commands
            .lock()
            .get(&session.generation)
            .cloned()
            .context("unknown retained worker")?;
        ensure_backend_worker(&worker).await?;
        // R2 has no reservation descriptor writer. A later writer must both
        // recheck the authenticated reservation and deliver the private pipe.
        anyhow::bail!("Backend launch requires authenticated reservation")
    }
}

#[tokio::test]
async fn retained_worker_requires_backend_flag_and_scope_reader() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    for (index, (flag, code)) in [
        ("--backend-id-extra", 0),
        ("--backend-id", 1),
        ("--backend-id", 0),
    ]
    .iter()
    .enumerate()
    {
        let worker = dir.path().join(index.to_string());
        std::fs::write(&worker,format!("#!/bin/sh\nif [ \"$1\" = --help ]; then echo {flag}; exit 0; fi\n[ \"$2\" = backend-launch-v1 ] || exit 1\nexit {code}\n")).unwrap();
        std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(ensure_backend_worker(&worker).await.is_ok(), index == 2);
    }
}

impl Broker {
    pub(super) fn worker_network(
        &self,
        session: &StartSession,
        provider: Option<&ProviderLaunchContext>,
    ) -> Result<Option<cowboy_provider_sdk::RuntimeNetworkPolicy>> {
        let network = provider.and_then(|p| p.network);
        if crate::machine_floor::required(&session.provider) {
            self.args
                .provider_store
                .require_custody(&session.provider)?;
            anyhow::ensure!(network.is_some(), "missing signed floor generation");
        }
        crate::machine_floor::p10_runtime::check_worker_launch(session, network.is_some())?;
        if network.is_some() && self.args.spawn_mode != SpawnMode::SystemdUser {
            anyhow::bail!("Provider network policy requires the systemd user spawn mode");
        }
        Ok(network)
    }
    pub(super) async fn apply_worker_network(
        &self,
        command: &mut Command,
        session: &StartSession,
        network: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
    ) {
        if crate::machine_floor::required(&session.provider) {
            command.args([crate::machine_floor::PROPERTY, crate::machine_floor::UNSET]);
        } else if let Some(property) = resolve_worker_network_property(
            session,
            network,
            self.args.host_ipv4_only_egress.as_ref(),
        )
        .await
        {
            command.arg(property);
        }
    }
}

impl Broker {
    // Observe all peers before Welcome, including workers predating a restart.
    // A failed check still permits registration for local drain and cleanup.
    pub(super) async fn observe_worker_floor(&self, id: &str, connection: u64, pid: Option<u32>) {
        self.attach_worker_peer_pid(id, connection, pid);
        if !crate::machine_floor::configured() {
            return;
        }
        let unit = format!("{}.service", worker_unit_name(&self.args.socket, id));
        let unit_verified = crate::machine_floor::process::verify_unit(&unit, pid)
            .await
            .is_ok();
        let host_cgroup_verified = if !unit_verified {
            #[cfg(target_os = "linux")]
            {
                if let Some(cfg) = self.args.host_ipv4_only_egress.as_ref() {
                    super::host_ipv4_only::verify_host_cgroup_ipv4_only(cfg)
                        .await
                        .is_ok()
                } else {
                    false
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        } else {
            false
        };
        let mut provider = {
            let mut workers = self.workers.lock();
            if let Some(peer) = workers
                .get_mut(id)
                .filter(|p| p.connection_id == connection)
            {
                if unit_verified {
                    peer.floor_confined = true;
                }
                if host_cgroup_verified {
                    peer.host_cgroup_confined = true;
                }
                peer.snapshot.launch.as_ref().map(|l| l.provider.clone())
            } else {
                None
            }
        };
        if provider.is_none() {
            provider = self.sessions.lock().get(id).map(|s| s.provider.clone());
        }
        crate::machine_floor::p10_runtime::observe_worker_unit_confinement(
            id,
            &unit,
            provider.as_deref(),
            unit_verified,
            host_cgroup_verified,
        );
    }

    pub(super) fn observe_worker_floor_after_launch(&self, id: &str) {
        if !crate::machine_floor::configured() {
            return;
        }
        let lease_key = crate::machine_floor::p10_runtime::worker_lease_key(id);
        if crate::machine_floor::p10_runtime::resident_leases().has_lease(&lease_key) {
            return;
        }
        let unit = format!("{}.service", worker_unit_name(&self.args.socket, id));
        let (provider, floor_confined, host_cgroup_confined) = {
            let workers = self.workers.lock();
            let Some(peer) = workers.get(id) else {
                return;
            };
            (
                peer.snapshot.launch.as_ref().map(|l| l.provider.clone()),
                peer.floor_confined,
                peer.host_cgroup_confined,
            )
        };
        crate::machine_floor::p10_runtime::observe_worker_unit_confinement(
            id,
            &unit,
            provider.as_deref(),
            floor_confined,
            host_cgroup_confined,
        );
    }
    pub(super) fn floor_prompt_allowed(&self, peer: &WorkerPeer) -> bool {
        if let Some(launch) = peer.snapshot.launch.as_ref()
            && !crate::machine_floor::p10_runtime::worker_lease_allows_prompt(
                &launch.session_id,
                &launch.provider,
            )
        {
            return false;
        }
        if !crate::machine_floor::configured() {
            return true;
        }
        let Some(launch) = peer.snapshot.launch.as_ref() else {
            return false;
        };
        !crate::machine_floor::required(&launch.provider)
            || (peer.floor_confined
                && peer.floor_binding.as_ref().is_some_and(|(id, digest)| {
                    id == &launch.provider && digest == &launch.provider_generation_digest
                })
                && self
                    .args
                    .provider_store
                    .require_custody(&launch.provider)
                    .is_ok())
    }
}

impl Broker {
    /// Deliver only to the exact live turn, never queue for a future worker.
    /// Validate and enqueue under the worker-map lock: rollout admission also
    /// takes workers before replacing, which records an actual Stop.
    pub(super) fn route_current_turn(&self, session_id: &str, command: WorkerCommand) -> bool {
        let workers = self.workers.lock();
        let Some(worker) = workers.get(session_id) else {
            return false;
        };
        let snapshot = &worker.snapshot;
        if worker.crashed_drain_fenced
            || !snapshot.draining_current_turn_supported()
            || matches!(snapshot.state, WorkerState::Exited | WorkerState::Crashed)
            || self.replacing.lock().contains_key(session_id)
        {
            return false;
        }
        let eligible = match &command {
            WorkerCommand::CancelTurn { target, .. } => {
                snapshot.delivery_controls.version > 0
                    && snapshot.worker_epoch == target.worker_epoch
                    && snapshot.current_turn_id.as_deref() == Some(target.turn_id.as_str())
            }
            WorkerCommand::Steer {
                worker_epoch,
                turn_id,
                next_checkpoint,
                ..
            } => {
                self.floor_prompt_allowed(worker)
                    && snapshot.worker_epoch == *worker_epoch
                    && snapshot.delivery_turn_id() == Some(turn_id.as_str())
                    && snapshot.supports_current_turn
                    && (!*next_checkpoint || snapshot.delivery_controls.next_checkpoint)
            }
            _ => unreachable!("not a current-turn command"),
        };
        eligible
            && worker
                .tx
                .send(Frame::WorkerCommand {
                    session_id: session_id.to_owned(),
                    command,
                })
                .is_ok()
    }

    pub(super) fn verify_floor_snapshot(
        &self,
        snapshot: &WorkerSnapshot,
        connection: u64,
    ) -> Option<(String, String)> {
        let launch = snapshot.launch.as_ref()?;
        if !crate::machine_floor::required(&launch.provider) {
            return None;
        }
        {
            let workers = self.workers.lock();
            let peer = workers.get(&snapshot.session_id)?;
            if peer.connection_id != connection
                || !peer.floor_confined
                || peer.floor_binding.is_some()
            {
                return None;
            }
        }
        self.args
            .provider_store
            .verify_worker_contract(launch)
            .ok()?;
        Some((
            launch.provider.clone(),
            launch.provider_generation_digest.clone(),
        ))
    }
    pub(super) fn awaiting_launch(peer: &WorkerPeer) -> bool {
        crate::machine_floor::configured() && peer.snapshot.launch.is_none()
    }
    pub(super) fn floor_refusal(&self, worker: Option<&WorkerPeer>) -> Option<String> {
        worker
            .filter(|w| !Self::awaiting_launch(w) && !self.floor_prompt_allowed(w))
            .map(|_| "unhanded: machine floor refused".into())
    }
}
