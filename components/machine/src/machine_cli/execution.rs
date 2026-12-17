//! Machine-owned target environment lifecycle. Each admitted session owns a
//! detached keeper; reconnect only reattaches and never recreates an incarnation.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, Semaphore};

use crate::execution_environment::{
    BindingV1, EnvironmentLocation, ExecutionAccess, RuntimeLocation, WorkspaceLocation,
};
use crate::execution_protocol::{self as keeper, LaunchContract, Scope};
use crate::machine_protocol::MachineWorkspace;
use crate::machine_protocol::execution::{Action, ExecutorInventory, Refusal, Request, Response};

mod abandonment;
mod automations;
pub mod environment;
mod isolation;
mod liveness;
mod preparation;
mod recovery;
mod retention;
mod risk_profile;
mod worktree_cleanup;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub schema: u16,
    pub host_command: PathBuf,
    pub executor: keeper::Executor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_cli: Option<keeper::Executor>,
    #[serde(default)]
    pub retention: Option<Retention>,
    /// The program that gives isolated sessions their own file view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    pub command: PathBuf,
    pub closure: PathBuf,
}

pub struct Manager {
    service_id: Option<String>,
    machine_id: String,
    state_dir: PathBuf,
    root: PathBuf,
    worktrees: crate::session_workspace::WorktreeRoots,
    /// Operator-declared names added to the base target environment.
    extra_environment: Vec<String>,
    /// Workspaces whose new sessions get a project environment.
    project_environments: environment::Activation,
    /// Which new sessions are isolated, and what those may reach.
    isolation: Option<isolation::Policy>,
    sandbox_works: tokio::sync::OnceCell<()>,
    logs: PathBuf,
    configuration: Option<Configuration>,
    systemd: bool,
    prepare: Mutex<()>,
    gates: parking_lot::Mutex<HashMap<String, Arc<Semaphore>>>,
    calls: Option<Arc<crate::managed_calls::host::CallHost>>,
    device_config: Option<crate::config::Handle>,
    broker_state: Option<crate::machine_broker::DurableStateView>,
    cleanup: worktree_cleanup::Inventory,
    manager_id: String,
    user_mcp_policy_state: parking_lot::Mutex<(u64, bool, Vec<String>)>,
}

impl Manager {
    /// A bound runtime may use only its exact Machine-prepared private entry.
    /// Neither an advertised source root nor a caller-supplied path substitutes
    /// for this marker, and checking it never creates or repairs an entry.
    pub(super) fn owns_runtime_entry(
        &self,
        session: &crate::runtime_wire::StartSession,
        workspaces: &[MachineWorkspace],
    ) -> bool {
        if let Some(record) = session
            .execution_binding
            .as_ref()
            .filter(|binding| binding.is_colocated())
        {
            return record.colocated().is_some_and(|binding| {
                self.service_id.is_some()
                    && binding.pending.machine_id == self.machine_id
                    && binding.accepts_launch(
                        &session.provider,
                        &session.session_id,
                        &session.provider_account_id,
                        &session.cwd,
                    )
                    && match binding.mode {
                        crate::execution_environment::ColocatedWorkspaceMode::Worktree => self
                            .worktrees
                            .for_session(&session.session_id)
                            .canonicalize()
                            .is_ok_and(|root| {
                                let checkout = root.join(&session.session_id);
                                checkout
                                    .symlink_metadata()
                                    .is_ok_and(|metadata| metadata.is_dir())
                                    && Path::new(&session.cwd).canonicalize().is_ok_and(|cwd| {
                                        cwd == Path::new(&session.cwd) && cwd.starts_with(&checkout)
                                    })
                            }),
                        crate::execution_environment::ColocatedWorkspaceMode::InPlaceNonGit => {
                            crate::session_workspace::colocated::verify_in_place_entry(
                                &binding,
                                &self.worktrees,
                                workspaces,
                            )
                        }
                    }
            });
        }
        if let Some(child) = session
            .execution_binding
            .as_ref()
            .and_then(|binding| binding.managed_child())
        {
            return preparation::owns_managed_child(self, &child, session);
        }
        if let Some(run) = session
            .execution_binding
            .as_ref()
            .and_then(|binding| binding.automation_run())
        {
            return self.owns_automation_run(&run, session);
        }
        let Some(binding) = session
            .execution_binding
            .as_ref()
            .and_then(|record| record.for_runtime(&self.machine_id, &session.cwd).ok())
        else {
            return false;
        };
        if !keeper::valid_operation_id(&session.session_id) || self.service_id.is_none() {
            return false;
        }
        let Ok(root) = self.root.join("runtime").canonicalize() else {
            return false;
        };
        let directory = root.join(&session.session_id);
        if Path::new(&session.cwd) != directory
            || directory.canonicalize().ok().as_ref() != Some(&directory)
        {
            return false;
        }
        let marker = directory.join("entry.json");
        for path in [&directory, &marker] {
            let Ok(metadata) = std::fs::symlink_metadata(path) else {
                return false;
            };
            if metadata.mode() & 0o077 != 0
                || metadata.uid() != rustix::process::geteuid().as_raw()
                || (path == &directory && !metadata.is_dir())
                || (path == &marker && (!metadata.is_file() || metadata.len() > 8192))
            {
                return false;
            }
        }
        let expected = serde_json::json!({"schema": 1, "service_id": self.service_id,
            "session_id": session.session_id, "runtime": binding.runtime});
        std::fs::read(marker)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            == Some(expected)
    }

    pub fn new(
        service_id: Option<String>,
        machine_id: String,
        state_dir: &Path,
        configuration: Option<Configuration>,
        systemd: bool,
    ) -> Result<Self> {
        if let Some(config) = &configuration {
            ensure!(
                config.schema == 1
                    && config.host_command.is_absolute()
                    && config
                        .sandbox
                        .as_ref()
                        .is_none_or(|path| path.is_absolute())
                    && Path::new(&config.executor.command).is_absolute()
                    && config.executor.sha256.len() == 64
                    && config
                        .executor
                        .sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                    && semver::Version::parse(&config.executor.version).is_ok()
                    && service_id
                        .as_deref()
                        .is_some_and(crate::service_identity::valid_service_id),
                "invalid execution component configuration"
            );
            if let Some(cli) = &config.agent_cli {
                keeper::agent_cli_directory(cli).map_err(anyhow::Error::msg)?;
            }
            if let Some(retention) = &config.retention {
                ensure!(
                    retention.command.is_absolute()
                        && retention.closure.parent() == Some(Path::new("/nix/store"))
                        && Path::new(&config.executor.command).starts_with(&retention.closure),
                    "invalid executor retention contract"
                );
            }
        }
        let root =
            crate::machine_broker::execution_namespace_root(state_dir, service_id.as_deref());
        sweep_dangling_control_aliases();
        Ok(Self {
            service_id,
            machine_id,
            state_dir: state_dir.to_owned(),
            root,
            worktrees: crate::session_workspace::WorktreeRoots::single(state_dir.join("worktrees")),
            extra_environment: Vec::new(),
            project_environments: environment::Activation::default(),
            isolation: None,
            sandbox_works: tokio::sync::OnceCell::new(),
            logs: crate::logs::directory(state_dir),
            configuration,
            systemd,
            prepare: Mutex::new(()),
            gates: parking_lot::Mutex::new(HashMap::new()),
            calls: None,
            device_config: None,
            broker_state: None,
            cleanup: worktree_cleanup::Inventory::default(),
            manager_id: random_id(),
            user_mcp_policy_state: parking_lot::Mutex::new((1, true, Vec::new())),
        })
    }

    /// Host managed-call gateways and managed child rounds on this Machine.
    pub fn with_calls(mut self, calls: Arc<crate::managed_calls::host::CallHost>) -> Self {
        self.calls = Some(calls);
        self
    }

    /// Attach live Broker view so Automation stop/reconcile queries inspect and
    /// terminate real workers instead of trusting launch markers.
    pub fn with_broker_state(
        mut self,
        broker_state: crate::machine_broker::DurableStateView,
    ) -> Self {
        self.broker_state = Some(broker_state);
        self
    }

    /// Resolve a bound session's authoritative `(workspace_root, source_path)`
    /// and storage environment for standalone background commands.
    #[must_use]
    pub fn background_session_context(
        &self,
        session_id: &str,
        workspace_root: &Path,
        source_path: Option<&Path>,
    ) -> crate::background_commands::SessionBindingContext {
        let bound = keeper::valid_operation_id(session_id)
            .then(|| self.root.join(session_id))
            .filter(|dir| !dir.join("closed.json").exists())
            .and_then(|dir| read_contract(&dir.join("contract.json")).ok())
            .map(|c| {
                let src = (!c.binding.workspace.source_path.is_empty())
                    .then(|| PathBuf::from(&c.binding.workspace.source_path));
                (PathBuf::from(&c.binding.workspace.cwd), src)
            });
        let mut env = std::collections::BTreeMap::new();
        for p in source_path
            .into_iter()
            .chain(std::iter::once(workspace_root))
        {
            if let Ok(extra) = self.worktrees.storage_environment(p) {
                env.extend(extra);
            }
        }
        (bound, env)
    }

    /// Attach live-reloadable Device configuration for `execution.user_mcp*`.
    pub fn with_device_config(mut self, device_config: crate::config::Handle) -> Self {
        let current = device_config.current();
        let enabled = current.get(&crate::config::schema::DEVICE_EXECUTION_USER_MCP);
        let allowlist = current.get(&crate::config::schema::DEVICE_EXECUTION_USER_MCP_ALLOWLIST);
        *self.user_mcp_policy_state.lock() = (1, enabled, allowlist);
        self.device_config = Some(device_config);
        self
    }

    /// Wrap in `Arc`, attach Device config, and start the level-triggered user MCP reconciler.
    pub fn start_with_device_config(self, device_config: crate::config::Handle) -> Arc<Self> {
        let manager = Arc::new(self.with_device_config(device_config));
        manager.start_user_mcp_reconciler();
        manager
    }

    fn user_mcp_policy_with_revision(&self) -> (u64, bool, Vec<String>) {
        let (enabled, allowlist) = match &self.device_config {
            Some(handle) => {
                let current = handle.current();
                (
                    current.get(&crate::config::schema::DEVICE_EXECUTION_USER_MCP),
                    current.get(&crate::config::schema::DEVICE_EXECUTION_USER_MCP_ALLOWLIST),
                )
            }
            None => (true, Vec::new()),
        };
        let mut state = self.user_mcp_policy_state.lock();
        if state.1 != enabled || state.2 != allowlist {
            state.0 = state.0.saturating_add(1);
            state.1 = enabled;
            state.2 = allowlist.clone();
        }
        (state.0, enabled, allowlist)
    }

    /// Level-triggered 5-second reconciliation watcher: on Manager startup and
    /// every tick while `user_mcp == false` or `user_mcp_allowlist` is non-empty,
    /// stops disallowed user MCP servers across all unconfirmed active keepers
    /// with bounded concurrency (8), bypassing the regular 24-permit semaphore.
    pub fn start_user_mcp_reconciler(self: &Arc<Self>) {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut confirmed: HashMap<String, u64> = HashMap::new();
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let (config_revision, enabled, allowlist) = manager.user_mcp_policy_with_revision();
                if enabled && allowlist.is_empty() {
                    continue;
                }
                manager
                    .reconcile_user_mcp_once(enabled, &allowlist, config_revision, &mut confirmed)
                    .await;
            }
        });
    }

    async fn reconcile_user_mcp_once(
        &self,
        enabled: bool,
        allowlist: &[String],
        config_revision: u64,
        confirmed: &mut HashMap<String, u64>,
    ) {
        use futures::StreamExt as _;
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let mut active_sessions = std::collections::HashSet::new();
        let mut pending = Vec::new();
        for entry in entries.flatten() {
            let Some(session_id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !keeper::valid_operation_id(&session_id) {
                continue;
            }
            let directory = entry.path();
            if directory.join("stopped.json").exists() || directory.join("closed.json").exists() {
                continue;
            }
            let contract_path = directory.join("contract.json");
            let Ok(contract) = read_contract(&contract_path) else {
                continue;
            };
            if contract.managed.is_some() || contract.session_id != session_id {
                continue;
            }
            active_sessions.insert(session_id.clone());
            if confirmed.get(&session_id).copied().unwrap_or(0) >= config_revision {
                continue;
            }
            pending.push((session_id, directory, contract));
        }
        confirmed.retain(|session_id, _| active_sessions.contains(session_id));
        if pending.is_empty() {
            return;
        }
        let keep_allowlist = if enabled {
            Some(allowlist.to_vec())
        } else {
            None
        };
        let results: Vec<(String, bool)> = futures::stream::iter(pending)
            .map(|(session_id, directory, contract)| {
                let keep = keep_allowlist.clone();
                async move {
                    let clean = self
                        .stop_user_mcp_for_keeper(&directory, &contract, keep, config_revision)
                        .await;
                    (session_id, clean)
                }
            })
            .buffer_unordered(8)
            .collect()
            .await;
        for (session_id, clean) in results {
            if clean {
                confirmed.insert(session_id, config_revision);
            }
        }
    }

    /// Direct keeper stop bypassing the 24-permit regular call semaphore.
    /// Returns `true` when the keeper confirmed zero remaining failures (or is
    /// gone / legacy pre-R2 returning `-32601`).
    async fn stop_user_mcp_for_keeper(
        &self,
        directory: &Path,
        contract: &LaunchContract,
        keep_allowlist: Option<Vec<String>>,
        config_revision: u64,
    ) -> bool {
        let params = match keep_allowlist {
            Some(allowlist) => serde_json::json!({
                "keepAllowlist": allowlist,
                "managerId": self.manager_id,
                "configRevision": config_revision,
            }),
            None => serde_json::json!({
                "managerId": self.manager_id,
                "configRevision": config_revision,
            }),
        };
        let command = keeper::Command::Invoke {
            invocation: keeper::Invocation {
                operation_id: format!("cowboy-mgr-stop-umcp-{}", random_id()),
                method: crate::execution_host::user_mcp::USER_MCP_STOP_METHOD.to_owned(),
                params,
            },
            wait_ms: 5_000,
        };
        match tokio::time::timeout(
            Duration::from_secs(6),
            exchange(directory, contract, command),
        )
        .await
        {
            Ok(Ok(keeper::Response::Operation {
                outcome: keeper::Outcome::Completed { reply },
            })) => {
                if let Some(failed) = reply
                    .pointer("/result/failed")
                    .and_then(serde_json::Value::as_u64)
                {
                    failed == 0
                } else {
                    // Legacy pre-R2 keeper forwards unknown method to codex exec-server (-32601)
                    // or managed child returns user_mcp_unsupported; neither can host user MCP.
                    reply
                        .pointer("/error/code")
                        .and_then(serde_json::Value::as_i64)
                        == Some(-32601)
                        || reply
                            .pointer("/error/data/code")
                            .and_then(serde_json::Value::as_str)
                            == Some("user_mcp_unsupported")
                }
            }
            Ok(Ok(keeper::Response::Refused {
                reason: keeper::Refusal::EnvironmentLost,
            })) => true,
            Ok(Err(error)) if liveness::missing_endpoint(&error) => true,
            _ => false,
        }
    }

    pub fn calls(&self) -> Option<&Arc<crate::managed_calls::host::CallHost>> {
        self.calls.as_ref()
    }

    fn managed_root(&self) -> PathBuf {
        self.root.join("managed")
    }

    /// Use the Machine's session worktree roots and copy the operator-declared
    /// variables, already validated by the Machine CLI, into target environments.
    pub fn with_placement(
        mut self,
        worktrees: crate::session_workspace::WorktreeRoots,
        extra_environment: Vec<String>,
        project_environments: environment::Activation,
    ) -> Self {
        self.worktrees = worktrees;
        self.extra_environment = extra_environment;
        self.project_environments = project_environments;
        self
    }

    fn inventory(&self) -> Response {
        Response::Inventory {
            executor: self.configuration.as_ref().map(|config| ExecutorInventory {
                protocol: 1,
                digest: format!("sha256:{}", config.executor.sha256),
                version: config.executor.version.clone(),
            }),
        }
    }

    pub(super) fn accepts_identity(&self, request: &Request) -> bool {
        Some(&request.service_id) == self.service_id.as_ref()
            && request.machine_id == self.machine_id
    }

    pub async fn request(&self, request: Request, workspaces: &[MachineWorkspace]) -> Response {
        if !self.accepts_identity(&request) {
            return Response::Refused {
                reason: Refusal::IdentityMismatch,
            };
        }
        match request.action {
            Action::Recover { session_id, intent } => {
                match self.recover(&session_id, &intent).await {
                    Ok(binding) => Response::Prepared { binding },
                    Err(reason) => self.not_started(&session_id, reason),
                }
            }
            Action::PrepareRuntime { session_id } => {
                match self.prepare_runtime(&session_id).await {
                    Ok(runtime) => Response::RuntimePrepared { runtime },
                    Err(reason) => Response::Refused { reason },
                }
            }
            Action::WorktreeCleanup { operation } => self.worktree_cleanup(operation),
            Action::Inventory => self.inventory(),
            Action::Close {
                session_id,
                binding,
            } => self.ended(&session_id, self.close(&session_id, &binding).await),
            Action::AbandonPreparation {
                session_id,
                preparation,
            } => self.ended(&session_id, self.abandon(&session_id, &preparation).await),
            Action::SelectEnvironment {
                session_id,
                workspace_id,
                selection,
            } => {
                self.select_environment(&session_id, &workspace_id, &selection, workspaces)
                    .await
            }
            Action::Prepare {
                session_id,
                workspace_id,
                runtime,
                base_session_id,
                include_uncommitted,
            } => {
                self.prepare_response(
                    &session_id,
                    &workspace_id,
                    runtime,
                    base_session_id.as_deref(),
                    include_uncommitted,
                    workspaces,
                )
                .await
            }
            Action::Call {
                session_id,
                binding,
                command,
            } => match self.call(&session_id, &binding, command).await {
                Ok(response) => Response::Call { response },
                Err(reason) => Response::Refused { reason },
            },
            // Only the connection-bound handler can confirm a gateway.
            Action::InstallCallGateway { .. } => Response::Refused {
                reason: Refusal::Unavailable,
            },
            Action::RevokeCallGateway { grant } => match &self.calls {
                Some(calls) => {
                    calls.revoke(&grant);
                    Response::CallGateway
                }
                None => Response::CallGateway,
            },
            Action::InspectRiskProfile { cwd, root, base } => {
                self.inspect_risk_profile(cwd, root, base, workspaces).await
            }
            action @ (Action::DeliverManagedArtifact { .. }
            | Action::PrepareManagedRound { .. }
            | Action::PreflightManagedRound { .. }) => {
                self.handle_managed_input(action, workspaces).await
            }
            Action::PrepareManagedEnvironment {
                child_session_id,
                runtime,
            } => match self
                .prepare_managed(&child_session_id, runtime, workspaces)
                .await
            {
                Ok(binding) => Response::Prepared { binding },
                Err(reason) => self.not_started(&child_session_id, reason),
            },
            Action::CloseManagedChild { child_session_id } => {
                self.close_managed_child(&child_session_id).await
            }
            action @ (Action::PrepareAutomationRun { .. }
            | Action::StopAutomationRun { .. }
            | Action::CommitAutomationCheckpoint { .. }
            | Action::ReconcileAutomationRun { .. }
            | Action::CaptureAutomationBundle { .. }) => {
                self.handle_automation_action(action, workspaces).await
            }
        }
    }

    async fn close_managed_child(&self, child_session_id: &str) -> Response {
        if !crate::managed_calls::valid_id(child_session_id) {
            return Response::Refused {
                reason: Refusal::InvalidRequest,
            };
        }
        // Stop a remote child's environment before removing the snapshot it executes in.
        if let Err(reason) = self.close_managed_environment(child_session_id).await {
            return Response::Refused { reason };
        }
        self.forget_isolation(child_session_id);
        match crate::managed_calls::snapshot::close(&self.managed_root(), child_session_id) {
            Ok(()) => Response::Closed,
            Err(_) => Response::Refused {
                reason: Refusal::EnvironmentLost,
            },
        }
    }

    /// The Machine-written identity of a managed child's snapshot directory.
    fn managed_identity(
        &self,
        child: &str,
    ) -> Result<crate::execution_environment::ManagedChildV1, Refusal> {
        let directory = self.managed_root().join(child);
        let marker = directory.join("snapshot.json");
        for path in [&directory, &marker] {
            let metadata = std::fs::symlink_metadata(path).map_err(|_| Refusal::EnvironmentLost)?;
            if metadata.uid() != rustix::process::geteuid().as_raw()
                || metadata.mode() & 0o077 != 0
                || (path == &directory && !metadata.is_dir())
                || (path == &marker && (!metadata.is_file() || metadata.len() > 16384))
            {
                return Err(Refusal::IdentityMismatch);
            }
        }
        let identity: crate::execution_environment::ManagedChildV1 =
            serde_json::from_slice(&std::fs::read(&marker).map_err(|_| Refusal::EnvironmentLost)?)
                .map_err(|_| Refusal::IdentityMismatch)?;
        let workspace = directory.join("workspace");
        if identity.validate().is_err()
            || identity.session_id != child
            || identity.machine_id != self.machine_id
            || Path::new(&identity.cwd) != workspace
            || workspace.canonicalize().ok().as_ref() != Some(&workspace)
        {
            return Err(Refusal::IdentityMismatch);
        }
        Ok(identity)
    }

    /// Start, or observe, the read-only environment of a managed child whose
    /// Agent runtime is on another Machine. The keeper enforces the profile.
    async fn prepare_managed(
        &self,
        child: &str,
        runtime: RuntimeLocation,
        workspaces: &[MachineWorkspace],
    ) -> Result<BindingV1, Refusal> {
        let config = self.configuration.as_ref().ok_or(Refusal::Unavailable)?;
        if !keeper::valid_operation_id(child)
            || !crate::managed_calls::valid_id(child)
            || self.service_id.is_none()
            || self.machine_id == "local"
            || runtime.machine_id == self.machine_id
            || !crate::managed_calls::valid_id(&runtime.machine_id)
            || !Path::new(&runtime.cwd).is_absolute()
        {
            return Err(Refusal::InvalidRequest);
        }
        let identity = self.managed_identity(child)?;
        let source = workspaces
            .iter()
            .find(|workspace| workspace.id == identity.workspace_id)
            .ok_or(Refusal::WorkspaceUnavailable)?
            .canonical_path
            .clone();
        let managed = keeper::ManagedExecution {
            profile: identity.profile,
            round_path: self
                .managed_root()
                .join(child)
                .join("round.json")
                .display()
                .to_string(),
        };
        let _gate = self.prepare.lock().await;
        let directory = self.root.join(child);
        let path = directory.join("contract.json");
        if directory.join("closed.json").exists() {
            return Err(Refusal::EnvironmentLost);
        }
        if path.exists() {
            let contract = read_contract(&path).map_err(|_| Refusal::EnvironmentLost)?;
            if contract.session_id != child
                || contract.binding.runtime != runtime
                || contract.binding.workspace.cwd != identity.cwd
                || contract.binding.workspace.id != identity.workspace_id
                || contract.binding.environment.machine_id != self.machine_id
                || contract.managed.as_ref() != Some(&managed)
            {
                return Err(Refusal::IdentityMismatch);
            }
            return match exchange(&directory, &contract, keeper::Command::Describe).await {
                Ok(keeper::Response::Ready { scope, .. })
                    if scope == Scope::from_binding(&contract.binding) =>
                {
                    Ok(contract.binding)
                }
                _ => Err(Refusal::EnvironmentLost),
            };
        }
        if directory.exists() {
            return Err(Refusal::EnvironmentLost);
        }
        std::fs::create_dir_all(&self.root).map_err(|_| Refusal::PreparationFailed)?;
        std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::PreparationFailed)?;
        let binding = BindingV1 {
            schema: 1,
            id: random_id(),
            revision: 1,
            runtime,
            environment: EnvironmentLocation {
                machine_id: self.machine_id.clone(),
                id: random_id(),
                incarnation: random_id(),
                executor_digest: format!("sha256:{}", config.executor.sha256),
                protocol: 1,
            },
            workspace: WorkspaceLocation {
                id: identity.workspace_id.clone(),
                worktree_id: child.to_owned(),
                source_path: source,
                cwd: identity.cwd.clone(),
            },
            access: ExecutionAccess::Project,
            managed: Some(crate::execution_environment::ManagedBindingV1 {
                parent_session_id: identity.parent_session_id.clone(),
                profile: identity.profile,
            }),
        };
        binding.validate().map_err(|_| Refusal::InvalidRequest)?;
        self.start_keeper(config, child, &directory, binding, None, Some(managed))
            .await
    }

    /// Stop a managed child's environment, if it has one. Absent is closed.
    async fn close_managed_environment(&self, child: &str) -> Result<(), Refusal> {
        let directory = self.root.join(child);
        let path = directory.join("contract.json");
        if !path.exists() {
            return Ok(());
        }
        let contract = read_contract(&path).map_err(|_| Refusal::EnvironmentLost)?;
        if contract.session_id != child || contract.managed.is_none() {
            return Err(Refusal::IdentityMismatch);
        }
        let _gate = self.prepare.lock().await;
        self.close_locked(child, &contract.binding).await
    }

    async fn prepare_runtime(&self, session_id: &str) -> Result<RuntimeLocation, Refusal> {
        if !keeper::valid_operation_id(session_id)
            || self.service_id.is_none()
            || self.machine_id == "local"
        {
            return Err(Refusal::InvalidRequest);
        }
        let _gate = self.prepare.lock().await;
        let root = self.root.join("runtime");
        std::fs::create_dir_all(&root).map_err(|_| Refusal::PreparationFailed)?;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::PreparationFailed)?;
        // Host state may have a canonical alias (macOS /var -> /private/var).
        // Publish the canonical parent, while still rejecting linked session
        // directories and requiring the exact persisted runtime identity.
        let root = root
            .canonicalize()
            .map_err(|_| Refusal::PreparationFailed)?;
        let directory = root.join(session_id);
        let runtime = RuntimeLocation {
            machine_id: self.machine_id.clone(),
            cwd: directory.display().to_string(),
        };
        let marker = directory.join("entry.json");
        let expected = serde_json::json!({"schema": 1, "service_id": self.service_id, "session_id": session_id, "runtime": runtime});
        if let Ok(metadata) = std::fs::symlink_metadata(&directory) {
            if !metadata.is_dir()
                || metadata.mode() & 0o077 != 0
                || metadata.uid() != rustix::process::geteuid().as_raw()
            {
                return Err(Refusal::IdentityMismatch);
            }
            let metadata =
                std::fs::symlink_metadata(&marker).map_err(|_| Refusal::EnvironmentLost)?;
            if !metadata.is_file() || metadata.len() > 8192 || metadata.mode() & 0o077 != 0 {
                return Err(Refusal::IdentityMismatch);
            }
            let existing: serde_json::Value = serde_json::from_slice(
                &std::fs::read(&marker).map_err(|_| Refusal::EnvironmentLost)?,
            )
            .map_err(|_| Refusal::EnvironmentLost)?;
            return if existing == expected {
                Ok(runtime)
            } else {
                Err(Refusal::IdentityMismatch)
            };
        }
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .map_err(|_| Refusal::PreparationFailed)?;
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&marker)
            .map_err(|_| Refusal::PreparationFailed)?;
        serde_json::to_writer(&file, &expected).map_err(|_| Refusal::PreparationFailed)?;
        file.sync_all().map_err(|_| Refusal::PreparationFailed)?;
        std::fs::File::open(&directory)
            .and_then(|file| file.sync_all())
            .map_err(|_| Refusal::PreparationFailed)?;
        Ok(runtime)
    }

    async fn prepare_response(
        &self,
        session_id: &str,
        workspace_id: &str,
        runtime: RuntimeLocation,
        base_session_id: Option<&str>,
        include_uncommitted: Option<bool>,
        workspaces: &[MachineWorkspace],
    ) -> Response {
        match self
            .prepare(
                session_id,
                workspace_id,
                runtime,
                base_session_id,
                include_uncommitted,
                workspaces,
            )
            .await
        {
            Ok(binding) => Response::Prepared { binding },
            Err(reason) => self.not_started(session_id, reason),
        }
    }

    async fn prepare(
        &self,
        session_id: &str,
        workspace_id: &str,
        runtime: RuntimeLocation,
        base_session_id: Option<&str>,
        include_uncommitted: Option<bool>,
        workspaces: &[MachineWorkspace],
    ) -> Result<BindingV1, Refusal> {
        let config = self.configuration.as_ref().ok_or(Refusal::Unavailable)?;
        if !keeper::valid_operation_id(session_id) || self.machine_id == "local" {
            return Err(Refusal::InvalidRequest);
        }
        let workspace = workspaces
            .iter()
            .find(|workspace| workspace.id == workspace_id)
            .ok_or(Refusal::WorkspaceUnavailable)?;
        if runtime.machine_id.is_empty()
            || runtime.machine_id.len() > 128
            || !Path::new(&runtime.cwd).is_absolute()
        {
            return Err(Refusal::InvalidRequest);
        }
        let _gate = self.prepare.lock().await;
        let directory = self.root.join(session_id);
        let path = directory.join("contract.json");
        if self.root.join("abandoned").join(session_id).exists()
            || directory.join("closed.json").exists()
        {
            return Err(Refusal::EnvironmentLost);
        }
        if path.exists() {
            let contract = read_contract(&path).map_err(|_| Refusal::EnvironmentLost)?;
            if contract.session_id != session_id
                || contract.binding.workspace.id != workspace_id
                || !preparation::same_source(&contract.binding.workspace.source_path, &workspace.canonical_path)
                || contract.binding.environment.machine_id != self.machine_id
                || contract.binding.runtime != runtime
                // A managed environment never becomes an ordinary one.
                || contract.managed.is_some()
            {
                return Err(Refusal::IdentityMismatch);
            }
            let ready = exchange(&directory, &contract, keeper::Command::Describe)
                .await
                .map_err(|_| Refusal::EnvironmentLost)?;
            return match ready {
                keeper::Response::Ready { scope, .. }
                    if scope == Scope::from_binding(&contract.binding) =>
                {
                    Ok(contract.binding)
                }
                _ => Err(Refusal::EnvironmentLost),
            };
        }
        // Interrupted directories are retained. Never guess whether a previous
        // worktree/contract/keeper attempt happened and start it a second time.
        if directory.exists() {
            return Err(Refusal::EnvironmentLost);
        }
        std::fs::create_dir_all(&self.root).map_err(|_| Refusal::PreparationFailed)?;
        std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::PreparationFailed)?;
        let count = std::fs::read_dir(&self.root)
            .map_err(|_| Refusal::PreparationFailed)?
            .filter(|entry| {
                entry
                    .as_ref()
                    .map_or(true, |entry| !entry.path().join("stopped.json").exists())
            })
            .take(513)
            .count();
        if count >= 512 {
            return Err(Refusal::Capacity);
        }
        let base_worktree = match base_session_id {
            Some(base) if keeper::valid_operation_id(base) => Some(
                self.worktrees
                    .for_source(base, Path::new(&workspace.canonical_path))
                    .map_err(|_| Refusal::WorkspaceUnavailable)?
                    .join(base),
            ),
            Some(_) => return Err(Refusal::InvalidRequest),
            None => None,
        };
        let prepared = crate::session_workspace::prepare(
            crate::session_workspace::PrepareWorkspaceRequest {
                root: workspace.canonical_path.clone(),
                session_id: session_id.to_owned(),
                base_session_id: base_session_id.map(str::to_owned),
                include_uncommitted,
                base_worktree,
            },
            self.worktrees
                .for_source(session_id, Path::new(&workspace.canonical_path))
                .map_err(|_| Refusal::WorkspaceUnavailable)?,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%session_id, error = %format!("{error:#}"), "session workspace preparation failed");
            Refusal::WorkspaceUnavailable
        })?;
        let binding = BindingV1 {
            schema: 1,
            id: random_id(),
            revision: 1,
            runtime,
            environment: EnvironmentLocation {
                machine_id: self.machine_id.clone(),
                id: random_id(),
                incarnation: random_id(),
                executor_digest: format!("sha256:{}", config.executor.sha256),
                protocol: 1,
            },
            workspace: WorkspaceLocation {
                id: workspace_id.to_owned(),
                worktree_id: session_id.to_owned(),
                // Keep the advertised identity; preparation resolves symlinks
                // internally to perform Git operations on physical storage.
                source_path: workspace.canonical_path.clone(),
                cwd: prepared.path,
            },
            access: ExecutionAccess::Project,
            managed: None,
        };
        binding.validate().map_err(|_| Refusal::InvalidRequest)?;
        let call_context = self
            .calls
            .as_ref()
            .and_then(|calls| calls.context_path(session_id))
            .map(|path| path.display().to_string());
        self.start_keeper(config, session_id, &directory, binding, call_context, None)
            .await
    }

    /// Create an admitted environment's private directory, contract and keeper.
    /// The caller holds the preparation gate and has checked that neither the
    /// directory nor a tombstone exists.
    async fn start_keeper(
        &self,
        config: &Configuration,
        session_id: &str,
        directory: &Path,
        binding: BindingV1,
        call_context: Option<String>,
        managed: Option<keeper::ManagedExecution>,
    ) -> Result<BindingV1, Refusal> {
        let path = directory.join("contract.json");
        let mut environment: BTreeMap<String, String> = crate::execution_target_environment::BASE
            .into_iter()
            .chain(self.extra_environment.iter().map(String::as_str))
            .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
            .collect();
        environment.extend(
            self.worktrees
                .storage_environment(Path::new(&binding.workspace.source_path))
                .map_err(|_| Refusal::WorkspaceUnavailable)?,
        );
        environment.extend(
            self.worktrees
                .storage_environment(Path::new(&binding.workspace.cwd))
                .map_err(|_| Refusal::WorkspaceUnavailable)?,
        );
        let agent_cli = if managed.is_none() {
            config.agent_cli.clone()
        } else {
            None
        };
        if let Some(cli) = &agent_cli {
            keeper::prepend_agent_cli(cli, &mut environment)
                .map_err(|_| Refusal::PreparationFailed)?;
        }
        if environment.len() > crate::execution_target_environment::MAX {
            return Err(Refusal::PreparationFailed);
        }
        std::fs::create_dir(directory).map_err(|_| Refusal::EnvironmentLost)?;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::PreparationFailed)?;
        retention::retain(config.retention.as_ref(), directory, agent_cli.as_ref()).await?;
        let contract = LaunchContract {
            schema: 1,
            session_id: session_id.to_owned(),
            binding: binding.clone(),
            executor: config.executor.clone(),
            agent_cli,
            capability: format!("{}{}", random_id(), random_id()),
            environment,
            call_context,
            managed,
        };
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| Refusal::PreparationFailed)?;
        serde_json::to_writer(&file, &contract).map_err(|_| Refusal::PreparationFailed)?;
        file.sync_all().map_err(|_| Refusal::PreparationFailed)?;
        std::fs::File::open(directory)
            .and_then(|file| file.sync_all())
            .map_err(|_| Refusal::PreparationFailed)?;
        self.spawn(config, &path, directory, &binding)
            .await
            .map_err(|_| Refusal::PreparationFailed)?;
        self.await_ready(directory, &contract).await
    }

    /// Wait for a keeper that was just started, in the mode admitted for it.
    async fn await_ready(
        &self,
        directory: &Path,
        contract: &LaunchContract,
    ) -> Result<BindingV1, Refusal> {
        let binding = &contract.binding;
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Ok(keeper::Response::Ready {
                    scope,
                    initialization,
                    ..
                }) = exchange(directory, contract, keeper::Command::Describe).await
                    && scope == Scope::from_binding(binding)
                {
                    return if self.isolation_confirmed(directory, &initialization) {
                        Ok(binding.clone())
                    } else {
                        Err(Refusal::IdentityMismatch)
                    };
                }
                if directory
                    .join(crate::execution_host::view::FAILURE)
                    .exists()
                {
                    return Err(Refusal::PreparationFailed);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| Refusal::EnvironmentLost)?
    }

    async fn spawn(
        &self,
        config: &Configuration,
        contract: &Path,
        directory: &Path,
        binding: &BindingV1,
    ) -> Result<()> {
        liveness::record_boot(directory)?;
        self.project_environments.admit(directory, binding)?;
        if let Err(error) = self.admit_isolation(directory, &read_contract(contract)?) {
            let reason: String = format!("{error:#}").chars().take(600).collect();
            std::fs::write(directory.join(crate::execution_host::view::FAILURE), reason)?;
            return Err(error);
        }
        let mut process = if self.systemd {
            let mut process = tokio::process::Command::new("systemd-run");
            process.args([
                "--user",
                "--quiet",
                "--collect",
                "--service-type=exec",
                "--property=Restart=no",
                "--property=KillMode=control-group",
                "--property=TimeoutStopSec=15s",
                // The keeper runs each native start in a child cgroup of its own.
                "--property=Delegate=yes",
                "--property=Slice=cowboy-agents.slice",
                &format!(
                    "--unit=cowboy-execution-{}",
                    binding.environment.incarnation
                ),
            ]);
            process.arg(&config.host_command);
            process
        } else {
            let mut process = tokio::process::Command::new(&config.host_command);
            process.process_group(0);
            process
        };
        process
            .args(["--contract"])
            .arg(contract)
            .args(["--state-dir"])
            .arg(directory)
            .arg("--logs-dir")
            .arg(&self.logs)
            .arg("--socket")
            .arg(control_socket(directory, binding)?);
        if let Some(sandbox) = &config.sandbox {
            process.arg("--sandbox").arg(sandbox);
        }
        process
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        let mut child = process.spawn().context("starting execution keeper")?;
        if self.systemd {
            ensure!(
                tokio::time::timeout(Duration::from_secs(10), child.wait())
                    .await??
                    .success(),
                "execution unit refused"
            );
        } else {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Ok(())
    }

    async fn call(
        &self,
        session_id: &str,
        binding: &BindingV1,
        command: keeper::Command,
    ) -> Result<keeper::Response, Refusal> {
        if !keeper::valid_operation_id(session_id)
            || binding.validate().is_err()
            || binding.environment.machine_id != self.machine_id
        {
            return Err(Refusal::InvalidRequest);
        }
        let directory = self.root.join(session_id);
        let watches_lifetime = matches!(&command, keeper::Command::Events { .. });
        if directory.join("closed.json").exists() {
            if watches_lifetime
                && validate_close_marker(&directory.join("stopped.json"), binding).is_ok()
            {
                return Ok(keeper::Response::Closed);
            }
            return Err(Refusal::EnvironmentLost);
        }
        let contract = read_contract(&directory.join("contract.json"))
            .map_err(|_| Refusal::EnvironmentLost)?;
        if contract.session_id != session_id || &contract.binding != binding {
            return Err(Refusal::IdentityMismatch);
        }
        let gate = {
            let mut gates = self.gates.lock();
            if !gates.contains_key(session_id) && gates.len() >= 512 {
                return Err(Refusal::Capacity);
            }
            Arc::clone(
                gates
                    .entry(session_id.to_owned())
                    .or_insert_with(|| Arc::new(Semaphore::new(24))),
            )
        };
        let _permit = gate.try_acquire().map_err(|_| Refusal::Capacity)?;
        let command = match command {
            keeper::Command::Invoke {
                mut invocation,
                wait_ms,
            } if invocation.method == crate::execution_host::user_mcp::USER_MCP_LIST_METHOD
                || invocation.method == crate::execution_host::user_mcp::USER_MCP_START_METHOD =>
            {
                let (config_revision, enabled, allowlist) = self.user_mcp_policy_with_revision();
                if let Some(obj) = invocation.params.as_object_mut() {
                    obj.remove("managerGate");
                }
                if !enabled {
                    let _ = self
                        .stop_user_mcp_for_keeper(&directory, &contract, None, config_revision)
                        .await;
                    return Ok(keeper::Response::Operation {
                        outcome: keeper::Outcome::Completed {
                            reply: crate::execution_host::user_mcp::error_reply(
                                "user_mcp_disabled",
                                "user MCP servers disabled by device configuration",
                            ),
                        },
                    });
                }
                if !invocation.params.is_object() {
                    invocation.params = serde_json::json!({});
                }
                invocation.params.as_object_mut().expect("object").insert(
                    "managerGate".to_owned(),
                    serde_json::json!({
                        "enabled": true,
                        "allowlist": allowlist,
                        "managerId": self.manager_id,
                        "configRevision": config_revision,
                    }),
                );
                keeper::Command::Invoke {
                    invocation,
                    wait_ms,
                }
            }
            keeper::Command::Invoke {
                mut invocation,
                wait_ms,
            } if invocation.method == crate::execution_host::user_mcp::USER_MCP_STOP_METHOD => {
                // Caller-originated stops may not forge keepAllowlist, managerId, or configRevision.
                if let Some(obj) = invocation.params.as_object_mut() {
                    obj.remove("keepAllowlist");
                    obj.remove("managerId");
                    obj.remove("configRevision");
                }
                keeper::Command::Invoke {
                    invocation,
                    wait_ms,
                }
            }
            other => other,
        };
        match exchange(&directory, &contract, command).await {
            Ok(response) => Ok(response),
            Err(error)
                if liveness::missing_endpoint(&error)
                    && liveness::lifetime_gone(&directory, binding, self.systemd).await =>
            {
                if watches_lifetime {
                    Ok(keeper::Response::Closed)
                } else {
                    Err(Refusal::EnvironmentLost)
                }
            }
            Err(_) => Err(Refusal::Unavailable),
        }
    }

    async fn close(&self, session_id: &str, binding: &BindingV1) -> Result<(), Refusal> {
        if !keeper::valid_operation_id(session_id)
            || binding.validate().is_err()
            || binding.environment.machine_id != self.machine_id
        {
            return Err(Refusal::InvalidRequest);
        }
        let _gate = self.prepare.lock().await;
        self.close_locked(session_id, binding).await
    }

    async fn close_locked(&self, session_id: &str, binding: &BindingV1) -> Result<(), Refusal> {
        let directory = self.root.join(session_id);
        let contract = read_contract(&directory.join("contract.json"))
            .map_err(|_| Refusal::EnvironmentLost)?;
        if contract.session_id != session_id || &contract.binding != binding {
            return Err(Refusal::IdentityMismatch);
        }
        if directory.join("stopped.json").exists() {
            return validate_close_marker(&directory.join("stopped.json"), binding);
        }
        // Record the permanent fence before stopping. A lost stop reply can be
        // retried against this exact unit, but preparation can never restart it.
        write_close_marker(&directory, "closed.json", binding)?;
        if self.systemd {
            let unit = format!(
                "cowboy-execution-{}.service",
                binding.environment.incarnation
            );
            let status = tokio::time::timeout(
                Duration::from_secs(20),
                tokio::process::Command::new("systemctl")
                    .args(["--user", "stop", &unit])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .status(),
            )
            .await;
            if !matches!(status, Ok(Ok(status)) if status.success()) {
                // --collect removes a fully stopped unit. A missing unit is a
                // valid repeat observation, not permission to stop another one.
                let observation = tokio::time::timeout(
                    Duration::from_secs(3),
                    tokio::process::Command::new("systemctl")
                        .args([
                            "--user",
                            "show",
                            &unit,
                            "--property=LoadState",
                            "--property=ActiveState",
                        ])
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .kill_on_drop(true)
                        .output(),
                )
                .await;
                if !matches!(observation, Ok(Ok(output)) if output.status.success() && String::from_utf8_lossy(&output.stdout).lines().any(|line| line == "LoadState=not-found") && String::from_utf8_lossy(&output.stdout).lines().any(|line| line == "ActiveState=inactive"))
                {
                    return Err(Refusal::Unavailable);
                }
            }
        } else if !liveness::boot_changed(&directory) {
            let response = exchange(&directory, &contract, keeper::Command::Shutdown)
                .await
                .map_err(|_| Refusal::Unavailable)?;
            if response != keeper::Response::Closed {
                return Err(Refusal::Unavailable);
            }
        }
        // Stopped native bytes need no GC root. The marker ends every retry: it is last.
        environment::release(&directory);
        write_close_marker(&directory, "stopped.json", binding)?;
        self.gates.lock().remove(session_id);
        // A stopped lifetime is never contacted again; drop its socket alias.
        remove_control_alias(binding);
        Ok(())
    }
}

fn write_close_marker(directory: &Path, name: &str, binding: &BindingV1) -> Result<(), Refusal> {
    match std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(directory.join(name))
    {
        Ok(file) => {
            serde_json::to_writer(&file, &keeper::Scope::from_binding(binding))
                .map_err(|_| Refusal::Unavailable)?;
            file.sync_all().map_err(|_| Refusal::Unavailable)?;
            std::fs::File::open(directory)
                .and_then(|file| file.sync_all())
                .map_err(|_| Refusal::Unavailable)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            validate_close_marker(&directory.join(name), binding)?;
        }
        Err(_) => return Err(Refusal::Unavailable),
    }
    Ok(())
}

fn validate_close_marker(path: &Path, binding: &BindingV1) -> Result<(), Refusal> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| Refusal::Unavailable)?;
    if !metadata.is_file()
        || metadata.len() > 8192
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(Refusal::IdentityMismatch);
    }
    let scope: keeper::Scope =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| Refusal::Unavailable)?)
            .map_err(|_| Refusal::IdentityMismatch)?;
    if scope != keeper::Scope::from_binding(binding) {
        return Err(Refusal::IdentityMismatch);
    }
    Ok(())
}

fn random_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn read_contract(path: &Path) -> Result<LaunchContract> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file()
            && metadata.permissions().mode() & 0o077 == 0
            && metadata.len() <= 64 * 1024,
        "invalid private execution contract"
    );
    let contract: LaunchContract = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| anyhow::anyhow!("execution contract unavailable"))?;
    contract.binding.validate().map_err(anyhow::Error::msg)?;
    ensure!(contract.schema == 1, "unsupported execution contract");
    Ok(contract)
}

async fn exchange(
    directory: &Path,
    contract: &LaunchContract,
    command: keeper::Command,
) -> Result<keeper::Response> {
    tokio::time::timeout(Duration::from_secs(24), async {
        let mut stream = UnixStream::connect(control_socket(directory, &contract.binding)?).await?;
        let request = keeper::Request {
            schema: 1,
            scope: Scope::from_binding(&contract.binding),
            capability: contract.capability.clone(),
            command,
        };
        let mut bytes = serde_json::to_vec(&request)?;
        ensure!(
            bytes.len() < keeper::MAX_FRAME_BYTES,
            "execution request exceeds limit"
        );
        bytes.push(b'\n');
        stream.write_all(&bytes).await?;
        let mut bytes = Vec::new();
        BufReader::new(stream)
            .take((keeper::MAX_FRAME_BYTES + 1) as u64)
            .read_until(b'\n', &mut bytes)
            .await?;
        ensure!(
            bytes.len() <= keeper::MAX_FRAME_BYTES && bytes.last() == Some(&b'\n'),
            "invalid execution response"
        );
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid execution response"))
    })
    .await?
}

fn control_root() -> PathBuf {
    PathBuf::from(format!(
        "/tmp/cowboy-execution-{}",
        rustix::process::geteuid().as_raw()
    ))
}

fn remove_control_alias(binding: &BindingV1) {
    let alias = control_root().join(&binding.environment.incarnation);
    if std::fs::symlink_metadata(&alias).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        let _ = std::fs::remove_file(alias);
    }
}

/// Aliases outlive their lifetimes when a session's directory is deleted; a
/// dangling one can never reach a keeper again. Best effort, at startup only.
fn sweep_dangling_control_aliases() {
    sweep_dangling_aliases_in(&control_root());
}

fn sweep_dangling_aliases_in(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_symlink()) && !path.exists() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Unix socket address limits apply to the path passed to bind/connect, not
/// the resolved directory. A private short alias keeps durable state under its
/// full Service namespace without depending on /run/user surviving a logout.
fn control_socket(directory: &Path, binding: &BindingV1) -> Result<PathBuf> {
    let uid = rustix::process::geteuid().as_raw();
    let root = control_root();
    match std::fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = std::fs::symlink_metadata(&root)?;
    ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "private control namespace unavailable"
    );
    let directory = std::fs::canonicalize(directory)?;
    let alias = root.join(&binding.environment.incarnation);
    match std::os::unix::fs::symlink(&directory, &alias) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                std::fs::read_link(&alias)? == directory,
                "execution control alias changed"
            );
        }
        Err(error) => return Err(error.into()),
    }
    Ok(alias.join("keeper.sock"))
}

#[cfg(test)]
mod managed_preflight_tests {
    use super::*;
    use crate::machine_protocol::execution::ManagedRoundPreflight;

    #[tokio::test]
    async fn preflight_refusal_does_not_create_an_execution_namespace() {
        let state = tempfile::tempdir().unwrap();
        let manager = Manager::new(
            Some("service-test".into()),
            "hawk".into(),
            state.path(),
            None,
            false,
        )
        .unwrap();
        let mut request = Request {
            service_id: "other-service".into(),
            machine_id: "hawk".into(),
            action: Action::PreflightManagedRound {
                preflight: Box::new(ManagedRoundPreflight {
                    cwd: state.path().join("missing").display().to_string(),
                    root: None,
                    base: None,
                    files: Vec::new(),
                    review: true,
                }),
            },
        };
        assert_eq!(
            manager.request(request.clone(), &[]).await,
            Response::Refused {
                reason: Refusal::IdentityMismatch
            }
        );
        request.service_id = "service-test".into();
        assert_eq!(
            manager.request(request, &[]).await,
            Response::ManagedRoundPreflight {
                refused: Some("source_unavailable".into())
            }
        );
        assert!(!manager.root.exists());
    }
}

#[cfg(test)]
mod user_mcp_manager_tests {
    use super::*;
    use tokio::net::UnixListener;

    async fn mock_keeper(
        dir: &Path,
        contract: &LaunchContract,
        replies: Arc<parking_lot::Mutex<Vec<serde_json::Value>>>,
    ) -> (
        tokio::task::JoinHandle<()>,
        Arc<parking_lot::Mutex<Vec<keeper::Invocation>>>,
    ) {
        let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let seen_task = Arc::clone(&seen);
        let sock_path = control_socket(dir, &contract.binding).unwrap();
        let listener = UnixListener::bind(&sock_path).unwrap();
        let expected_cap = contract.capability.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let (read, mut write) = stream.into_split();
                let mut reader = BufReader::new(read);
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let req: keeper::Request = serde_json::from_str(&line).unwrap();
                assert_eq!(req.capability, expected_cap);
                let response = match req.command {
                    keeper::Command::Invoke { invocation, .. } => {
                        seen_task.lock().push(invocation);
                        let reply = replies.lock().pop().unwrap_or_else(
                            || serde_json::json!({"result": {"stopped": 1, "failed": 0}}),
                        );
                        keeper::Response::Operation {
                            outcome: keeper::Outcome::Completed { reply },
                        }
                    }
                    _ => keeper::Response::Closed,
                };
                let mut bytes = serde_json::to_vec(&response).unwrap();
                bytes.push(b'\n');
                let _ = write.write_all(&bytes).await;
            }
        });
        (handle, seen)
    }

    pub(super) fn write_test_contract(root: &Path, session_id: &str) -> (PathBuf, LaunchContract) {
        let dir = root.join(session_id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let binding = BindingV1 {
            schema: 1,
            id: "binding-1".into(),
            revision: 1,
            runtime: RuntimeLocation {
                machine_id: "ovh".into(),
                cwd: "/runtime".into(),
            },
            environment: EnvironmentLocation {
                machine_id: "hawk".into(),
                id: "env-1".into(),
                incarnation: format!("inc-{session_id}-{}", random_id()),
                executor_digest: format!("sha256:{}", "a".repeat(64)),
                protocol: 1,
            },
            workspace: WorkspaceLocation {
                id: "ws-1".into(),
                worktree_id: session_id.into(),
                source_path: "/source".into(),
                cwd: "/worktree".into(),
            },
            access: ExecutionAccess::Project,
            managed: None,
        };
        let contract = LaunchContract {
            schema: keeper::SCHEMA,
            session_id: session_id.into(),
            capability: "b".repeat(64),
            binding,
            executor: keeper::Executor {
                command: "/bin/codex".into(),
                sha256: "a".repeat(64),
                version: "0.159.3".into(),
            },
            agent_cli: None,
            environment: BTreeMap::new(),
            call_context: None,
            managed: None,
        };
        std::fs::write(
            dir.join("contract.json"),
            serde_json::to_vec(&contract).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(
            dir.join("contract.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        (dir, contract)
    }

    #[tokio::test]
    async fn event_stream_requires_a_scoped_receipt_to_report_lifetime_loss() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr =
            Manager::new(Some("svc-1".into()), "hawk".into(), tmp.path(), None, false).unwrap();
        let session = "sess-keeper-loss";
        let (directory, contract) = write_test_contract(&mgr.root, session);
        let events = || keeper::Command::Events {
            after: 0,
            wait_ms: 0,
        };
        assert!(matches!(
            mgr.call(session, &contract.binding, events()).await,
            Err(Refusal::Unavailable)
        ));

        write_close_marker(&directory, "closed.json", &contract.binding).unwrap();
        assert!(matches!(
            mgr.call(session, &contract.binding, events()).await,
            Err(Refusal::EnvironmentLost)
        ));
        write_close_marker(&directory, "stopped.json", &contract.binding).unwrap();
        let mut stale = contract.binding.clone();
        stale.revision += 1;
        assert!(mgr.call(session, &stale, events()).await.is_err());
        assert_eq!(
            mgr.call(session, &contract.binding, events())
                .await
                .unwrap(),
            keeper::Response::Closed
        );
        assert!(matches!(
            mgr.call(session, &contract.binding, keeper::Command::Describe)
                .await,
            Err(Refusal::EnvironmentLost)
        ));
    }

    #[tokio::test]
    async fn manager_injects_gate_strips_spoof_and_reconciles_level_triggered_with_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let device_cfg = crate::config::Handle::new(
            crate::config::check_text(
                crate::config::Scope::Device,
                "schema = 1\n\n[execution]\nuser_mcp = true\nuser_mcp_allowlist = [\"GitHub\"]\n",
                None,
            )
            .config
            .unwrap(),
        );
        let mgr = Manager::new(Some("svc-1".into()), "hawk".into(), tmp.path(), None, false)
            .unwrap()
            .with_device_config(device_cfg.clone());
        let (dir, contract) = write_test_contract(&mgr.root, "sess-umcp-1");
        let replies = Arc::new(parking_lot::Mutex::new(vec![
            serde_json::json!({"result": {"servers": [], "omitted": []}}),
        ]));
        let (handle, seen) = mock_keeper(&dir, &contract, Arc::clone(&replies)).await;

        // 1. Caller attempts to spoof managerGate -> stripped and replaced with live allowlist.
        let resp = mgr
            .call(
                "sess-umcp-1",
                &contract.binding,
                keeper::Command::Invoke {
                    invocation: keeper::Invocation {
                        operation_id: "op-list-1".into(),
                        method: crate::execution_host::user_mcp::USER_MCP_LIST_METHOD.into(),
                        params: serde_json::json!({"managerGate": {"enabled": true, "allowlist": ["spoof"]}}),
                    },
                    wait_ms: 1_000,
                },
            )
            .await
            .unwrap();
        assert!(matches!(resp, keeper::Response::Operation { .. }));
        let inv = seen.lock().pop().unwrap();
        assert_eq!(
            inv.params["managerGate"]["allowlist"],
            serde_json::json!(["GitHub"])
        );
        assert_eq!(inv.params["managerGate"]["configRevision"], 1);

        // 2. Caller attempts to forge keepAllowlist and configRevision on stopUserMcp -> stripped!
        let _ = mgr
            .call(
                "sess-umcp-1",
                &contract.binding,
                keeper::Command::Invoke {
                    invocation: keeper::Invocation {
                        operation_id: "op-stop-caller".into(),
                        method: crate::execution_host::user_mcp::USER_MCP_STOP_METHOD.into(),
                        params: serde_json::json!({"keepAllowlist": ["evil"], "configRevision": 999}),
                    },
                    wait_ms: 1_000,
                },
            )
            .await
            .unwrap();
        let inv = seen.lock().pop().unwrap();
        assert!(inv.params.get("keepAllowlist").is_none());
        assert!(inv.params.get("configRevision").is_none());

        // 3. Level-triggered reconciler on restart with user_mcp=false:
        //    - bypasses saturated 24-permit semaphore!
        //    - retries when first stop returns failed=1, succeeds on second tick when failed=0!
        let sem = Arc::new(Semaphore::new(24));
        let _drain_all_permits = sem.acquire_many(24).await.unwrap();
        mgr.gates
            .lock()
            .insert("sess-umcp-1".into(), Arc::clone(&sem));

        // First reply: failed=1 (retry needed); second reply: failed=0 (confirmed clean).
        *replies.lock() = vec![
            serde_json::json!({"result": {"stopped": 1, "failed": 0}}),
            serde_json::json!({"result": {"stopped": 0, "failed": 1}}),
        ];
        let mut confirmed = HashMap::new();
        mgr.reconcile_user_mcp_once(false, &[], 1, &mut confirmed)
            .await;
        assert!(
            !confirmed.contains_key("sess-umcp-1"),
            "failed=1 must remain unconfirmed for retry"
        );
        assert_eq!(seen.lock().len(), 1);

        mgr.reconcile_user_mcp_once(false, &[], 1, &mut confirmed)
            .await;
        assert_eq!(confirmed.get("sess-umcp-1"), Some(&1));
        assert_eq!(seen.lock().len(), 2);

        // Third tick at same revision skips already-confirmed keeper.
        mgr.reconcile_user_mcp_once(false, &[], 1, &mut confirmed)
            .await;
        assert_eq!(seen.lock().len(), 2);

        handle.abort();
        remove_control_alias(&contract.binding);
    }
}
