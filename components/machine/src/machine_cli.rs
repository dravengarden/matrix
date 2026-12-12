//! CLI for the stable Machine host.

mod connection_extensions;
mod post_edit;
mod transport_headers;
mod wrap_up_hint;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use clap::{Parser, ValueEnum};
use futures::{SinkExt as _, StreamExt as _};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;

use crate::machine_auth::MachineIdentity;
use crate::machine_broker::{MachineBrokerArgs, SpawnMode};
use crate::machine_components::ComponentStore;
use crate::machine_plugins::{MachinePluginStore, PluginExecutionScope, UninstallAccess};
use crate::machine_protocol::plugin_step::{StepLookup, StepObservation};
use crate::machine_protocol::{
    AuthState, ComponentId, ComponentInventory, ComponentKind, ComponentState, ComponentUpdate,
    ConnectionMode, MACHINE_PROTOCOL_VERSION, MIN_MACHINE_PROTOCOL_VERSION, MachineCapacity,
    MachineCommand, MachineEvent, MachineFrame, MachineHello, MachineWorkspace, Platform,
    ProviderMaterializationState,
};

mod auth_watch;
mod command_browser;
mod command_login;
use command_login::login_account_store;
mod command_plugins;
mod command_provider_auth;
mod command_session_agents;
mod command_sessions;
mod command_telemetry;
pub mod execution;
pub mod host_resources;
mod installation;
mod liveness;
mod login_process;
mod login_sessions;
use login_sessions::{
    LoginConnection, LoginIo, cancel_and_wait_account_logins, has_active_account_login,
    request_login_cancel, submit_login_code,
};
pub(crate) use login_sessions::{LoginSession, LoginSessions};
mod auth_retention;
mod native_login;
mod native_logout;
mod network_policy;
#[cfg(target_os = "linux")]
mod observation;
mod projects;
mod reconnect;
mod resident_state;
use resident_state::{durable_state_reply, resident_provider_generations};
mod session_code;
use reconnect::Backoff;
pub mod telemetry_binding;
pub mod telemetry_export;
pub mod telemetry_recovery;
mod workspace_identity;

#[cfg(test)]
mod preflight_tests;

struct ControllerConfig {
    memory_relay: Option<Arc<crate::memory_relay::MemoryRelay>>,
    mcp_cli: Option<PathBuf>,
    execution: Arc<execution::Manager>,
    background_commands: Arc<crate::background_commands::Manager>,
    workflows: Arc<crate::workflows::Manager>,
    controller_url: String,
    service_id: Option<String>,
    plugin_operation_admission: bool,
    machine_id: String,
    display_name: String,
    identity: MachineIdentity,
    runtime_socket: PathBuf,
    workspaces: Arc<WorkspaceConfig>,
    components: Arc<ComponentStore>,
    providers: Arc<MachinePluginStore>,
    browsers: Arc<crate::machine_browser::BrowserManager>,
    zed_adapter_socket: Option<PathBuf>,
    code_adapter_socket: Option<PathBuf>,
    worktree_roots: crate::session_workspace::WorktreeRoots,
    state_dir: PathBuf,
    capacity: MachineCapacity,
    local: bool,
    provider_usage: crate::provider_usage_spool::ProviderUsageSpool,
    device_config: crate::config::Handle,
    durable_state: crate::machine_broker::DurableStateView,
}

impl ControllerConfig {
    /// Open this connection's login registry and point the browser manager at
    /// the connection. The two are independent: logins never reach the
    /// browser manager. Browser state events and display streams follow the
    /// connection; a replaced connection re-announces every running instance.
    fn attach_browsers(
        &self,
        protocol: u16,
        events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
        endpoint: &reqwest::Url,
    ) -> (
        LoginSessions,
        LoginConnection,
        crate::machine_browser::UplinkGuard,
    ) {
        let login_sessions: LoginSessions = Arc::default();
        let login_connection = LoginConnection(Arc::clone(&login_sessions));
        let uplink = self
            .browsers
            .attach(events.clone(), endpoint.clone(), protocol);
        (login_sessions, login_connection, uplink)
    }

    /// The command-family handlers' view of one connection.
    fn command_context(
        &self,
        protocol: u16,
        events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
        login_sessions: &LoginSessions,
        runtime_commands: &tokio::sync::mpsc::UnboundedSender<crate::runtime_wire::Frame>,
    ) -> MachineCommandContext {
        MachineCommandContext {
            protocol,
            execution_manager: Arc::clone(&self.execution),
            background_commands: Arc::clone(&self.background_commands),
            workflows: Arc::clone(&self.workflows),
            service_id: self.service_id.clone(),
            machine_id: self.machine_id.clone(),
            plugin_operation_admission: self.plugin_operation_admission,
            events: events.clone(),
            components: Arc::clone(&self.components),
            providers: Arc::clone(&self.providers),
            browsers: Arc::clone(&self.browsers),
            zed_adapter_socket: self.zed_adapter_socket.clone(),
            code_adapter_socket: self.code_adapter_socket.clone(),
            worktree_roots: self.worktree_roots.clone(),
            workspaces: Arc::clone(&self.workspaces),
            login_sessions: Arc::clone(login_sessions),
            runtime_commands: runtime_commands.clone(),
            durable_state: self.durable_state.clone(),
        }
    }
}

/// Host observations ride the heartbeat, but no more often than this.
// Every heartbeat: the Controller's memory reclaim acts on fresh headroom.
const HOST_RESOURCES_INTERVAL: Duration = Duration::from_secs(15);
/// The Machine's workspace *configuration*. Root identities deliberately stay
/// out of it: subscribers restart the Code adapter whenever this changes, and
/// replacing a root's object changes no trusted path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceSnapshot {
    owner: crate::machine_protocol::projects::Owner,
    revision: Option<String>,
    workspaces: Vec<MachineWorkspace>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceFile {
    version: u16,
    revision: String,
    workspaces: Vec<String>,
    /// Optional presentation paths, independent from opaque workspace IDs.
    #[serde(default)]
    display_names: std::collections::BTreeMap<String, String>,
}

struct WorkspaceConfig {
    path: PathBuf,
    managed_path: Option<PathBuf>,
    fallback: Vec<String>,
    identities: workspace_identity::SharedRootIdentities,
    session_identities: workspace_identity::SharedSessionRootIdentities,
    updates: tokio::sync::watch::Sender<WorkspaceSnapshot>,
    #[cfg(target_os = "linux")]
    observers: observation::Registry,
}

impl WorkspaceConfig {
    fn new(
        path: PathBuf,
        fallback: Vec<String>,
        managed_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let (updates, _) = tokio::sync::watch::channel(WorkspaceSnapshot {
            owner: crate::machine_protocol::projects::Owner::Host,
            revision: None,
            workspaces: vec![],
        });
        let config = Self {
            path,
            managed_path,
            fallback,
            identities: workspace_identity::SharedRootIdentities::default(),
            session_identities: workspace_identity::SharedSessionRootIdentities::default(),
            updates,
            #[cfg(target_os = "linux")]
            observers: observation::Registry::default(),
        };
        config.reload()?;
        Ok(config)
    }

    /// The adapter path verifies against the same registry that minted the
    /// advertised values; it never receives a copy it could reinterpret.
    fn identities(&self) -> workspace_identity::SharedRootIdentities {
        Arc::clone(&self.identities)
    }

    /// Capture configuration and identities together. A caller cannot mint
    /// identities from a snapshot superseded by an intervening reload.
    /// Object changes still never notify configuration subscribers.
    fn advertisement(
        &self,
    ) -> (
        WorkspaceSnapshot,
        Vec<crate::machine_protocol::WorkspaceRootIdentity>,
    ) {
        let mut identities = self.identities.lock();
        let snapshot = self.snapshot();
        let roots = identities.observe_roots(&snapshot.workspaces);
        (snapshot, roots)
    }

    fn snapshot(&self) -> WorkspaceSnapshot {
        self.updates.borrow().clone()
    }

    fn subscribe(&self) -> tokio::sync::watch::Receiver<WorkspaceSnapshot> {
        self.updates.subscribe()
    }

    fn reload(&self) -> anyhow::Result<WorkspaceSnapshot> {
        // Serialize loading, retirement and publication with advertisements
        // and adapter verification. Watch delivery may coalesce A -> B -> A;
        // the owner must still end A's original identity at B.
        let mut identities = self.identities.lock();
        let snapshot = self.load_snapshot()?;
        self.updates.send_if_modified(|current| {
            if *current == snapshot {
                false
            } else {
                identities.retain_configuration(&current.workspaces, &snapshot.workspaces);
                if current.workspaces != snapshot.workspaces {
                    self.session_identities
                        .lock()
                        .retain_configuration(&current.workspaces, &snapshot.workspaces);
                }
                current.clone_from(&snapshot);
                true
            }
        });
        Ok(snapshot)
    }
}

// The Machine and controller multiplex runtime traffic, adapter responses, and
// heartbeats over one full-duplex WebSocket. Keep all writes in dedicated
// tasks: a blocked local runtime socket or WebSocket sink must not stop the
// read/heartbeat loop from detecting the dead connection and reconnecting.
const MACHINE_FRAME_SEND_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSpawnMode {
    Direct,
    SystemdUser,
}

#[derive(Debug, Parser)]
#[command(name = "matrix-machine", version)]
pub struct Args {
    /// Owned immutable execution component configuration. Omission disables new
    /// environments; already-created keepers retain their exact local contract.
    #[arg(long, requires = "service_id")]
    execution_config: Option<PathBuf>,
    // Keep this stable path for detached workers that survive Machine upgrades.
    #[arg(long, default_value_os_t = crate::config::compat::machine_runtime_socket())]
    socket: PathBuf,
    #[arg(long, default_value = "cowboy-acp-worker")]
    worker_command: PathBuf,
    /// Optional bootstrap generation. Production leaves this empty and lets
    /// the active Matrix controller declare the desired generation + exact
    /// worker executable over IPC.
    #[arg(long, default_value = "")]
    desired_generation: String,
    #[arg(long, value_enum, default_value_t = CliSpawnMode::Direct)]
    spawn_mode: CliSpawnMode,
    // ACP permits one 60 s initialize retry, then independently bounds a new
    // session at 180 s and startup configuration at 60 s. Stay above that
    // 360 s worst case so the Machine host never preempts the phase-aware error.
    #[arg(long, default_value_t = 375)]
    worker_ready_timeout_seconds: u64,
    /// Matrix controller base URL.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_CONTROLLER_URL", "COWBOY_MACHINE_CONTROLLER_URL"),
        required_unless_present_any = ["provider_usage_status", "check_telemetry_writer_policy", "cache_runtime_artifact", "complete_absent_uninstall", "check_portable_session_deletion"]
    )]
    controller_url: Option<String>,
    /// Stable identity of the Matrix Service that owns this local namespace.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_SERVICE_ID", "COWBOY_MACHINE_SERVICE_ID"))]
    service_id: Option<String>,
    /// Enable protocol-ten durable uninstall only after a journal-reader
    /// Machine is the accepted rollback floor. Requires a pinned Service id.
    #[arg(long, requires = "service_id")]
    plugin_operation_admission: bool,
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_ID", "COWBOY_MACHINE_ID"), default_value = "local")]
    machine_id: String,
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_DISPLAY_NAME", "COWBOY_MACHINE_DISPLAY_NAME"))]
    display_name: Option<String>,
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_STATE_DIR", "COWBOY_MACHINE_STATE_DIR"),
        default_value_os_t = crate::config::compat::prefer_matrix_path(".matrix-machine".into(), ".cowboy-machine".into())
    )]
    state_dir: PathBuf,
    /// Session worktree root, for example on a scratch disk. Defaults to
    /// `<state-dir>/worktrees`; sessions already created there stay in place.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_WORKTREE_ROOT", "COWBOY_MACHINE_WORKTREE_ROOT"))]
    worktree_root: Option<PathBuf>,
    /// Place a source checkout's new worktrees and build caches on another
    /// disk. Repeat /absolute/source=/absolute/storage; both must exist and
    /// storage needs the host-provisioned .cowboy-storage marker (see docs).
    #[arg(long = "workspace-storage-root", value_name = "SOURCE=STORAGE")]
    workspace_storage_roots: Vec<crate::session_workspace::WorkspaceStorage>,
    /// Extra variable names copied from the Machine into execution
    /// environments, such as host tool locations. Comma-separated in the
    /// environment variable.
    #[arg(
        long = "execution-env",
        env = crate::config::compat::env_name("MATRIX_MACHINE_EXECUTION_ENV", "COWBOY_MACHINE_EXECUTION_ENV"),
        value_delimiter = ','
    )]
    execution_env: Vec<String>,
    /// Offline maintenance (stop the resident Machine first): roll one uncertain uninstall forward.
    #[arg(long, requires = "service_id", conflicts_with_all = ["controller_url", "provider_usage_status", "check_telemetry_writer_policy", "cache_runtime_artifact"])]
    complete_absent_uninstall: Option<String>,
    /// Apply: the preview's request digest (and --confirm-remove-active its active_generation).
    #[arg(long, requires = "complete_absent_uninstall")]
    confirm_uninstall_digest: Option<String>,
    #[arg(long, requires = "confirm_uninstall_digest")]
    confirm_remove_active: Option<String>,
    /// Print the durable provider-usage outbox status as JSON and exit. This
    /// opens the SQLite spool read-only and does not contact the controller.
    #[arg(long, default_value_t = false)]
    provider_usage_status: bool,
    /// Cache public runtime bytes by digest without installing or executing them.
    /// Requires an existing absolute Service state directory. Signed installation
    /// authority is still checked separately when the Controller requests install.
    #[arg(long, requires = "artifact_sha256", conflicts_with_all = ["provider_usage_status", "check_telemetry_writer_policy", "controller_url", "plugin_operation_admission"])]
    cache_runtime_artifact: Option<PathBuf>,
    #[arg(long, requires = "cache_runtime_artifact")]
    artifact_sha256: Option<String>,
    /// Validate the local telemetry writer policy and print a closed JSON
    /// report without opening Machine state or contacting the controller.
    /// This does not check runtime identity, destination policy or readiness.
    #[arg(long, conflicts_with = "provider_usage_status")]
    check_telemetry_writer_policy: bool,
    /// Read-only guard used by portable launchers before host selection.
    /// Authenticates cached host selection; a committed terminal journal still
    /// has no admitted portable recovery reader.
    #[arg(long, conflicts_with_all = ["provider_usage_status", "check_telemetry_writer_policy", "cache_runtime_artifact", "complete_absent_uninstall"])]
    check_portable_session_deletion: bool,
    /// Machine-local ingestion socket for provider gateways.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_PROVIDER_USAGE_SOCKET", "COWBOY_MACHINE_PROVIDER_USAGE_SOCKET"),
        default_value_os_t = crate::config::compat::machine_usage_socket()
    )]
    provider_usage_socket: PathBuf,
    /// One-time secret. Prefer the environment variable so it is absent from
    /// shell history; omit after the first successful enrollment.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_ENROLLMENT_TOKEN", "COWBOY_MACHINE_ENROLLMENT_TOKEN"))]
    enrollment_token: Option<String>,
    /// Mode-0600 one-time token file. It is removed after enrollment.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_ENROLLMENT_TOKEN_FILE", "COWBOY_MACHINE_ENROLLMENT_TOKEN_FILE"))]
    enrollment_token_file: Option<PathBuf>,
    /// Trusted remote launch root in `id=/absolute/path` form. Repeat for each
    /// workspace the controller may target.
    #[arg(
        long = "workspace",
        env = crate::config::compat::env_name("MATRIX_MACHINE_WORKSPACES", "COWBOY_MACHINE_WORKSPACES"),
        value_delimiter = ','
    )]
    workspaces: Vec<String>,
    /// Declarative workspace contract. When absent, `--workspace` remains the
    /// compatibility fallback for non-Nix and older installations.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_WORKSPACE_CONFIG", "COWBOY_MACHINE_WORKSPACE_CONFIG"),
        default_value_os_t = crate::config::compat::prefer_matrix_path("/etc/matrix-machine/workspaces.json".into(), "/etc/cowboy-machine/workspaces.json".into())
    )]
    workspace_config: PathBuf,
    /// Ed25519/OpenSSH public key allowed to sign managed component artifacts.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_ARTIFACT_PUBLIC_KEY", "COWBOY_MACHINE_ARTIFACT_PUBLIC_KEY"))]
    artifact_public_key: Option<PathBuf>,
    /// Unix socket of the Matrix-managed versioned Zed adapter payload.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_ZED_ADAPTER_SOCKET", "COWBOY_MACHINE_ZED_ADAPTER_SOCKET"))]
    zed_adapter_socket: Option<PathBuf>,
    /// Unix socket of the Matrix-managed filesystem/Git adapter payload.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_CODE_ADAPTER_SOCKET", "COWBOY_MACHINE_CODE_ADAPTER_SOCKET"))]
    code_adapter_socket: Option<PathBuf>,
    /// Maximum detached ACP sessions accepted by this Machine. Overrides the
    /// Device configuration's `capacity.max_sessions` (default 8).
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_MAX_SESSIONS", "COWBOY_MACHINE_MAX_SESSIONS"))]
    max_sessions: Option<u32>,
    /// Keep existing sessions alive while refusing new placement. Overrides
    /// the Device configuration's `capacity.draining` (default false).
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_DRAINING", "COWBOY_MACHINE_DRAINING"),
        num_args = 0..=1,
        default_missing_value = "true"
    )]
    draining: Option<bool>,
    /// Mark this authenticated Machine as colocated with the controller for
    /// display and scheduling preference only. Runtime traffic still uses the
    /// normal Machine WebSocket protocol.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_LOCAL", "COWBOY_MACHINE_LOCAL"), default_value_t = false)]
    local: bool,
    /// Declare that PID 1 enforces `IPAddressDeny=::/0` (with only loopback/ULA
    /// IPv6 exceptions) on this user's `user-<uid>.slice`. When live kernel
    /// verification succeeds, validated colocated `direct-native` workers omit
    /// `RestrictAddressFamilies=` so `NoNewPrivs` stays 0 and setuid `sudo` works.
    /// Fails closed to unit `RestrictAddressFamilies=` on any verification error.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_HOST_IPV4_ONLY_EGRESS", "COWBOY_MACHINE_HOST_IPV4_ONLY_EGRESS"),
        default_value_t = false
    )]
    host_ipv4_only_egress: bool,
    /// Absolute path to the system `systemctl` binary used to inspect
    /// `user-<uid>.slice` when `--host-ipv4-only-egress` is enabled.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_MACHINE_HOST_IPV4_ONLY_EGRESS_SYSTEMCTL", "COWBOY_MACHINE_HOST_IPV4_ONLY_EGRESS_SYSTEMCTL"),
        default_value = crate::machine_broker::DEFAULT_HOST_IPV4_ONLY_SYSTEMCTL
    )]
    host_ipv4_only_egress_systemctl: PathBuf,
}

#[derive(Serialize)]
struct EnrollmentRequest<'a> {
    token: &'a str,
    public_key: &'a str,
    encryption_public_key: &'a str,
}

#[derive(Deserialize)]
struct EnrollmentResponse {
    service_id: String,
    machine_id: String,
    fingerprint: String,
}

/// Parse the stable local-mode CLI and run the existing detached ACP broker.
///
/// # Errors
/// Returns when broker startup or its listener fails.
pub async fn run(command_name: &'static str) -> anyhow::Result<()> {
    // Unlike the full Cowboy daemon, the small Machine binary does not start
    // SQLx first. Make the shared TLS provider explicit instead of depending
    // on another subsystem's initialization order.
    let _ = rustls::crypto::ring::default_provider().install_default();
    crate::logs::init_stderr();
    let args =
        Args::parse_from(std::iter::once(command_name.to_owned()).chain(std::env::args().skip(1)));
    run_args(args).await
}

async fn run_args(args: Args) -> anyhow::Result<()> {
    if args.check_portable_session_deletion {
        crate::session_deletion_admission::require_empty_portable_namespace(&args.state_dir)?;
        crate::machine_components::check_portable_host_cache(
            &args.state_dir,
            args.artifact_public_key.as_deref(),
        )?;
        println!(
            "{}",
            serde_json::json!({"admitted": true, "writer": false, "host_cache_guard": 2})
        );
        return Ok(());
    }
    if let Some(operation) = &args.complete_absent_uninstall {
        let result = crate::machine_plugins::complete_absent_uninstall(
            &args.state_dir,
            args.service_id.as_deref().context("Service id required")?,
            &args.machine_id,
            operation,
            args.confirm_uninstall_digest
                .as_deref()
                .map(|digest| (digest, args.confirm_remove_active.as_deref())),
        )?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(source) = &args.cache_runtime_artifact {
        let digest = args
            .artifact_sha256
            .as_deref()
            .context("artifact SHA-256 required")?;
        let bytes = MachinePluginStore::cache_runtime_artifact(&args.state_dir, source, digest)?;
        println!(
            "{}",
            serde_json::json!({"cached": true, "sha256": digest, "bytes": bytes, "installed": false})
        );
        return Ok(());
    }
    anyhow::ensure!(
        !(args.check_telemetry_writer_policy && args.provider_usage_status),
        "Machine diagnostic modes are mutually exclusive"
    );
    if args.provider_usage_status {
        let status = crate::provider_usage_spool::ProviderUsageSpool::read_status(
            &args.state_dir.join("provider-usage.sqlite3"),
        )?;
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    // Reject an initially invalid policy before ComponentStore or PluginStore
    // can create state. Actual journal startup independently reloads it; this
    // inspection is not an activation or an atomic configuration transaction.
    let preflight = crate::telemetry_plugin::writer_admission::preflight::inspect(&args.state_dir)?;
    if args.check_telemetry_writer_policy {
        println!("{}", serde_json::to_string_pretty(&preflight)?);
        return Ok(());
    }
    // An invalid Device configuration refuses startup before any state is
    // created, so a rolling update keeps the previous instance running.
    let device_config_path = crate::config::Scope::Device.path_in(&args.state_dir);
    let device_config = crate::config::Handle::new(crate::config::load(
        crate::config::Scope::Device,
        &device_config_path,
    )?);
    let _device_config_watch =
        crate::machine_broker::liveness::watch(&device_config, device_config_path);
    let file_buffers_policy = crate::config::file_buffers::path(&args.state_dir);
    let _file_buffers_policy =
        crate::config::file_buffers::start(device_config.clone(), file_buffers_policy.clone())?;
    let bootstrap_acp_generation = if args.desired_generation.is_empty() {
        env!("CARGO_PKG_VERSION").to_owned()
    } else {
        args.desired_generation.clone()
    };
    let components = Arc::new(ComponentStore::new(
        args.state_dir.join("components"),
        args.artifact_public_key.as_deref(),
        bootstrap_acp_generation.clone(),
    )?);
    let (providers, _code_maintenance, browsers) =
        start_plugin_runtime(&args, &device_config).await?;
    // Reader floor 6a420ff5 is accepted for both components and Hawk's cold
    // bootstrap. Unadmitted Machines still open read-only without adoption.
    const INSTALLATION_TRACKING_ENABLED: bool = true;
    if INSTALLATION_TRACKING_ENABLED && args.plugin_operation_admission {
        providers.enable_installation_tracking().await?;
    }
    tracing::info!(
        writer_enabled = INSTALLATION_TRACKING_ENABLED && args.plugin_operation_admission,
        "Plugin installation incarnation journal ready"
    );
    let active_acp = components
        .active()?
        .into_iter()
        .find(|(component, _)| component.id.kind == ComponentKind::AcpRuntime);
    let desired_generation = active_acp.as_ref().map_or_else(
        || bootstrap_acp_generation,
        |(component, _)| component.generation.clone(),
    );
    let worker_command =
        active_acp.map_or_else(|| args.worker_command.clone(), |(_, executable)| executable);
    let (execution_config_path, mcp_cli) =
        connection_extensions::execution_paths(&args, &worker_command);
    providers.set_worker_command(worker_command.clone());
    let log_directory = crate::logs::directory(&args.state_dir);
    let mut log_context = crate::logs::Context::new("cowboy-machine");
    log_context.machine = resolve_runtime_machine_id(&args.machine_id, &args.state_dir, None);
    log_context.generation = desired_generation.clone();
    let log_guard = crate::logs::init(log_directory.clone(), log_context)?.track_outcome();
    let mut worker_environment = managed_provider_environment(&components, &worker_command)?;
    worker_environment.insert(
        "COWBOY_LOGS_DIR".into(),
        log_directory.display().to_string(),
    );
    worker_environment.insert(
        crate::config::file_buffers::POLICY_ENV.into(),
        file_buffers_policy.display().to_string(),
    );
    let worktree_roots = machine_worktree_roots(args.worktree_root.clone(), &args.state_dir)
        .with_storage(args.workspace_storage_roots)?;
    let execution_env = validate_execution_env(args.execution_env.clone())?;
    let environment_names: BTreeSet<_> = crate::execution_target_environment::BASE
        .into_iter()
        .chain(worktree_roots.storage_environment_names())
        .map(str::to_owned)
        .chain(execution_env.iter().cloned())
        .collect();
    anyhow::ensure!(
        environment_names.len() <= crate::execution_target_environment::MAX,
        "execution environment including workspace storage exceeds the variable limit"
    );
    // Memory is optional: a relay that cannot start leaves sessions without it.
    let memory_relay = if args.service_id.is_some() {
        crate::memory_relay::MemoryRelay::start(&args.state_dir)
            .await
            .inspect_err(|error| tracing::warn!(%error, "memory relay unavailable"))
            .ok()
    } else {
        None
    };
    let workspaces = Arc::new(WorkspaceConfig::new(
        args.workspace_config,
        args.workspaces,
        Some(args.state_dir.join("projects.json")),
    )?);
    let mut broker = MachineBrokerArgs {
        socket: args.socket.clone(),
        worker_command,
        desired_generation,
        spawn_mode: match args.spawn_mode {
            CliSpawnMode::Direct => SpawnMode::Direct,
            CliSpawnMode::SystemdUser => SpawnMode::SystemdUser,
        },
        worker_environment,
        provider_store: Arc::clone(&providers),
        worktree_root: worktree_roots.clone(),
        configured_workspaces: Some(Arc::new({
            let workspaces = Arc::clone(&workspaces);
            move || workspaces.snapshot().workspaces
        })),
        worker_ready_timeout: std::time::Duration::from_secs(args.worker_ready_timeout_seconds),
        call_context_root: Some(args.state_dir.clone()),
        memory_relay: memory_relay.clone(),
        host_ipv4_only_egress: args.host_ipv4_only_egress.then(|| {
            crate::machine_broker::HostIpv4OnlyEgressConfig::new(
                args.host_ipv4_only_egress_systemctl.clone(),
            )
        }),
    };
    let controller_url = args
        .controller_url
        .context("--controller-url is required outside Machine diagnostic modes")?;
    validate_controller_url(&controller_url)?;
    if let Some(service_id) = args.service_id.as_deref() {
        anyhow::ensure!(
            crate::service_identity::valid_service_id(service_id),
            "invalid Matrix Service id"
        );
    }
    let identity = MachineIdentity::load_or_create(&args.state_dir)?;
    let display_name = args.display_name.unwrap_or_else(default_display_name);
    let file_token = args
        .enrollment_token_file
        .as_ref()
        .filter(|path| path.exists())
        .map(std::fs::read_to_string)
        .transpose()
        .context("reading Machine enrollment token file")?;
    let enrolled_machine_id = if let Some(token) = args
        .enrollment_token
        .as_deref()
        .or(file_token.as_deref().map(str::trim))
    {
        let machine_id = enroll(
            &controller_url,
            token,
            identity.public_key(),
            providers.encryption_public_key(),
            args.service_id.as_deref(),
        )
        .await?;
        persist_enrolled_machine_id(&args.state_dir, &machine_id)?;
        if let Some(path) = args.enrollment_token_file.as_ref() {
            std::fs::remove_file(path).context("removing consumed enrollment token file")?;
        }
        Some(machine_id)
    } else {
        None
    };
    let machine_id = resolve_runtime_machine_id(
        &args.machine_id,
        &args.state_dir,
        enrolled_machine_id.as_deref(),
    );
    log_guard.set_machine(&machine_id)?;
    broker
        .worker_environment
        .insert("COWBOY_LOGS_MACHINE_ID".into(), machine_id.clone());
    let code_adapter_socket = args.code_adapter_socket.clone();
    let zed_adapter_socket = args.zed_adapter_socket.clone();
    let provider_usage = crate::provider_usage_spool::ProviderUsageSpool::open(
        &args.state_dir.join("provider-usage.sqlite3"),
    )?;
    let durable_state = crate::machine_broker::DurableStateView::default();
    let (execution, background_commands, workflows) =
        command_sessions::start_execution_and_background(command_sessions::ExecutionStartup {
            service_id: args.service_id.clone(),
            machine_id: machine_id.clone(),
            state_dir: args.state_dir.clone(),
            systemd_user: matches!(args.spawn_mode, CliSpawnMode::SystemdUser),
            execution_config_path,
            worktree_roots: worktree_roots.clone(),
            execution_env,
            device_config: device_config.clone(),
            durable_state: durable_state.clone(),
            sockets: [
                Some(args.socket.clone()),
                Some(args.provider_usage_socket.clone()),
                zed_adapter_socket.clone(),
                code_adapter_socket.clone(),
            ],
        })?;
    let deletion_service_id = args.service_id.clone();
    let controller = reconnect::run(ControllerConfig {
        memory_relay,
        mcp_cli,
        execution,
        background_commands,
        workflows,
        controller_url,
        service_id: args.service_id,
        plugin_operation_admission: args.plugin_operation_admission,
        machine_id: machine_id.clone(),
        display_name,
        identity,
        runtime_socket: args.socket,
        workspaces: Arc::clone(&workspaces),
        components: Arc::clone(&components),
        providers,
        browsers,
        zed_adapter_socket: zed_adapter_socket.clone(),
        code_adapter_socket: code_adapter_socket.clone(),
        worktree_roots: worktree_roots.clone(),
        state_dir: args.state_dir.clone(),
        // Explicit command-line or environment values win over the file.
        capacity: MachineCapacity {
            max_sessions: args
                .max_sessions
                .unwrap_or_else(|| {
                    u32::try_from(device_config.get(&crate::config::schema::DEVICE_MAX_SESSIONS))
                        .unwrap_or(u32::MAX)
                })
                .max(1),
            draining: args
                .draining
                .unwrap_or_else(|| device_config.get(&crate::config::schema::DEVICE_DRAINING)),
        },
        local: args.local,
        provider_usage: provider_usage.clone(),
        device_config: device_config.clone(),
        durable_state: durable_state.clone(),
    });
    let provider_usage_listener =
        crate::provider_usage_spool::serve(args.provider_usage_socket, provider_usage);
    let code_adapter = supervise_code_adapter(
        Arc::clone(&components),
        code_adapter_socket,
        args.state_dir.join("bootstrap/cowboy-code-adapter"),
        worktree_roots,
        Arc::clone(&workspaces),
        log_directory,
        machine_id.clone(),
    );
    let zed_adapter = supervise_zed_adapter(
        Arc::clone(&components),
        zed_adapter_socket,
        args.state_dir.join("zed"),
    );
    let result = tokio::try_join!(
        crate::machine_broker::run_with_deletion_reader(
            broker,
            args.state_dir.join("session-deletions"),
            args.state_dir.join("session-cleanups"),
            args.state_dir.join("session-incarnations"),
            crate::machine_broker::deletions::Owner {
                machine_id,
                service_id: deletion_service_id,
            },
            durable_state,
        ),
        controller,
        provider_usage_listener,
        code_adapter,
        zed_adapter
    )
    .map(|_| ());
    log_guard.finish(result)
}

/// Open the Plugin store, start its Code maintenance and bring up the browser
/// manager on top of it. Units of a previous Machine process are adopted or
/// stopped before any Controller can address them.
async fn start_plugin_runtime(
    args: &Args,
    device_config: &crate::config::Handle,
) -> anyhow::Result<(
    Arc<MachinePluginStore>,
    tokio::task::JoinHandle<()>,
    Arc<crate::machine_browser::BrowserManager>,
)> {
    let state_dir = &args.state_dir;
    let providers = Arc::new(MachinePluginStore::new(
        state_dir,
        current_platform(),
        std::env::consts::ARCH.to_owned(),
    )?);
    if let Some(service_id) = args.service_id.as_deref() {
        providers.set_service_id(service_id.to_owned());
    }
    let code_maintenance = providers.configure_code_maintenance(device_config.clone())?;
    let browsers = crate::machine_browser::BrowserManager::new(
        state_dir,
        Arc::clone(&providers),
        Some(device_config.clone()),
        host_resources::memory_headroom_bytes,
    )?;
    browsers.reconcile_at_start().await;
    Ok((providers, code_maintenance, browsers))
}

fn managed_provider_environment(
    components: &ComponentStore,
    worker_command: &Path,
) -> anyhow::Result<BTreeMap<String, String>> {
    let disabled = disabled_provider_slots();
    let active = components.active()?;
    let has = |kind, slots: &[&str]| {
        active.iter().any(|(component, _)| {
            component.id.kind == kind
                && slots.contains(&component.id.slot.as_str())
                && !disabled.iter().any(|slot| slot == &component.id.slot)
        })
    };
    let installed = |kind, slots: &[&str]| {
        active.iter().any(|(component, _)| {
            component.id.kind == kind && slots.contains(&component.id.slot.as_str())
        })
    };
    let mut environment = BTreeMap::new();
    for (plugin_id, slot) in crate::plugin_runtime_args::adapter_plugins() {
        if !crate::plugin_runtime_args::adapter_runtime_enabled(slot, &disabled) {
            continue;
        }
        for suffix in ["CMD", "ARGS", "EXECUTABLE"] {
            let key = crate::plugin_runtime_args::acp_env_key(plugin_id, suffix);
            if let Ok(value) = std::env::var(&key)
                && !value.trim().is_empty()
            {
                environment.insert(key, value);
            }
        }
    }
    pin_cli_runtime_args(&mut environment, &disabled);
    for plugin_id in crate::plugin_runtime_args::isolated_shell_plugins() {
        if disabled.iter().any(|slot| slot == plugin_id) {
            continue;
        }
        let Some(shell) = crate::claude_shell::resolve(plugin_id, &|key| std::env::var(key).ok())
        else {
            continue;
        };
        // Pin the same readiness-checked path into every detached worker. This
        // preserves a nonstandard inherited shell across the systemd boundary;
        // isolated-shell adapters remove this control variable before starting.
        environment.insert(
            crate::plugin_runtime_args::acp_env_key(plugin_id, "SHELL"),
            shell,
        );
    }
    for detect in crate::plugin_runtime_args::path_detect() {
        if detect.args.is_some() {
            continue;
        }
        let Some(slot) = crate::plugin_runtime_args::adapter_slot_for_provider(detect.plugin_id)
        else {
            continue;
        };
        if !crate::plugin_runtime_args::adapter_runtime_enabled(slot, &disabled) {
            continue;
        }
        let occupants = crate::plugin_runtime_args::occupancy_provider_ids(slot);
        if !installed(ComponentKind::ProviderAdapter, &occupants) {
            continue;
        }
        environment.insert(
            crate::plugin_runtime_args::acp_env_key(detect.plugin_id, "CMD"),
            components
                .command_path(detect.command)
                .display()
                .to_string(),
        );
    }
    // Keep npm ownership of the Codex adapter while correcting its App Server
    // resume request at the worker boundary. A signed standalone ACP runtime
    // may omit the sibling shim and own its complete provider contract instead.
    let codex_proxy = worker_command.with_file_name("cowboy-codex-app-server");
    if crate::plugin_runtime_args::adapter_runtime_enabled("codex", &disabled)
        && codex_proxy.is_file()
    {
        environment.insert("CODEX_PATH".to_owned(), codex_proxy.display().to_string());
    }
    for (plugin_id, command) in crate::plugin_runtime_args::cli_executable_plugins() {
        let Some(slot) = crate::plugin_runtime_args::adapter_slot_for_provider(plugin_id) else {
            continue;
        };
        if !crate::plugin_runtime_args::adapter_runtime_enabled(slot, &disabled) {
            continue;
        }
        let occupants = crate::plugin_runtime_args::occupancy_provider_ids(slot);
        let managed_cli = installed(ComponentKind::ProviderCli, &occupants)
            .then(|| components.command_path(command));
        let configured = environment
            .get(&crate::plugin_runtime_args::acp_env_key(
                plugin_id,
                "EXECUTABLE",
            ))
            .map(PathBuf::from);
        let adapter_sibling = environment
            .get(&crate::plugin_runtime_args::acp_env_key(plugin_id, "CMD"))
            .map(PathBuf::from)
            .and_then(|path| path.parent().map(|parent| parent.join(command)))
            .filter(|path| path.is_file());
        let path_command = command_on_path(command);
        if let Some(executable) = managed_cli
            .or(configured)
            .or(adapter_sibling)
            .or(path_command)
        {
            environment.insert(
                crate::plugin_runtime_args::acp_env_key(plugin_id, "EXECUTABLE"),
                executable.display().to_string(),
            );
        }
    }
    for detect in crate::plugin_runtime_args::path_detect() {
        let Some(slot) = crate::plugin_runtime_args::adapter_slot_for_provider(detect.plugin_id)
        else {
            continue;
        };
        if detect.args.is_none() {
            continue;
        }
        if !has(ComponentKind::ProviderCli, &[slot]) {
            continue;
        }
        environment.insert(
            crate::plugin_runtime_args::acp_env_key(detect.plugin_id, "CMD"),
            components
                .command_path(detect.command)
                .display()
                .to_string(),
        );
    }
    Ok(environment)
}

fn pin_cli_runtime_args(environment: &mut BTreeMap<String, String>, disabled: &[String]) {
    for detect in crate::plugin_runtime_args::path_detect() {
        let Some(args) = &detect.args else {
            continue;
        };
        let Some(slot) = crate::plugin_runtime_args::adapter_slot_for_provider(detect.plugin_id)
        else {
            continue;
        };
        let key = crate::plugin_runtime_args::acp_env_key(detect.plugin_id, "ARGS");
        if crate::plugin_runtime_args::adapter_runtime_enabled(slot, disabled) {
            // The bootstrap CLI is inherited from the host service, while signed
            // provider components are resolved above. Keep both paths on the same
            // app-owned argument contract so a stale unit environment cannot put
            // this agent-only flag before the `agent` subcommand.
            environment.insert(key, args.clone());
        } else {
            environment.remove(&key);
        }
    }
}

fn command_on_path(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(command))
        .find(|candidate| candidate.is_file())
}

fn disabled_provider_slots() -> Vec<String> {
    disabled_provider_slots_from(
        &std::env::var("COWBOY_MACHINE_DISABLED_PROVIDERS").unwrap_or_default(),
    )
}

fn disabled_provider_slots_from(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|slot| !slot.is_empty())
        .map(crate::plugin_runtime_args::normalize_disabled_provider_slot)
        .collect()
}

async fn supervise_zed_adapter(
    components: Arc<ComponentStore>,
    socket: Option<PathBuf>,
    state_dir: PathBuf,
) -> anyhow::Result<()> {
    let Some(socket) = socket else {
        return std::future::pending().await;
    };
    loop {
        let active = components.active()?;
        let Some((_, adapter, server)) = selected_zed_pair(&active) else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let mut child = tokio::process::Command::new(&adapter)
            .arg("serve")
            .arg("--socket")
            .arg(&socket)
            .arg("--zed-server")
            .arg(&server)
            .arg("--state-dir")
            .arg(&state_dir)
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", adapter.display()))?;
        loop {
            tokio::select! {
                status = child.wait() => {
                    tracing::warn!(?status, "Zed adapter exited");
                    break;
                }
                () = tokio::time::sleep(Duration::from_secs(2)) => {
                    let active = components.active().unwrap_or_default();
                    let current = selected_zed_pair(&active);
                    if current.as_ref().map(|(_, adapter, server)| (adapter, server))
                        != Some((&adapter, &server))
                    {
                        child.kill().await?;
                        let _ = child.wait().await;
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn selected_zed_pair(
    active: &[(crate::machine_protocol::DesiredComponent, PathBuf)],
) -> Option<(String, PathBuf, PathBuf)> {
    active.iter().rev().find_map(|(adapter, adapter_path)| {
        (adapter.id.kind == ComponentKind::ZedAdapter).then(|| {
            active
                .iter()
                .find(|(server, _)| {
                    server.id.kind == ComponentKind::ZedServer && server.id.slot == adapter.id.slot
                })
                .map(|(_, server_path)| {
                    (
                        adapter.id.slot.clone(),
                        adapter_path.clone(),
                        server_path.clone(),
                    )
                })
        })?
    })
}

async fn supervise_code_adapter(
    components: Arc<ComponentStore>,
    socket: Option<PathBuf>,
    bootstrap: PathBuf,
    worktree_roots: crate::session_workspace::WorktreeRoots,
    workspaces: Arc<WorkspaceConfig>,
    logs: PathBuf,
    machine_id: String,
) -> anyhow::Result<()> {
    let Some(socket) = socket else {
        return std::future::pending().await;
    };
    let mut workspace_updates = workspaces.subscribe();
    loop {
        let active_command = components.command_path("cowboy-code-adapter");
        let Some(executable) = select_code_adapter_executable(&active_command, &bootstrap) else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let workspace_snapshot = workspaces.snapshot();
        let mut process = tokio::process::Command::new(&executable);
        process.arg("--socket").arg(&socket);
        process
            .env("COWBOY_LOGS_DIR", &logs)
            .env("COWBOY_LOGS_MACHINE_ID", &machine_id);
        for root in code_adapter_trusted_roots(&worktree_roots, &workspace_snapshot.workspaces) {
            process.arg("--workspace").arg(root);
        }
        let mut child = process
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", executable.display()))?;
        loop {
            tokio::select! {
                status = child.wait() => {
                    tracing::warn!(?status, "Code adapter exited");
                    break;
                }
                () = tokio::time::sleep(Duration::from_secs(2)) => {
                    if select_code_adapter_executable(&active_command, &bootstrap).as_ref() != Some(&executable) {
                        child.kill().await?;
                        let _ = child.wait().await;
                        break;
                    }
                }
                changed = workspace_updates.changed() => {
                    changed.context("workspace configuration channel closed")?;
                    child.kill().await?;
                    let _ = child.wait().await;
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn select_code_adapter_executable(active: &Path, bootstrap: &Path) -> Option<PathBuf> {
    active
        .canonicalize()
        .ok()
        .or_else(|| bootstrap.canonicalize().ok())
}

fn code_adapter_trusted_roots(
    worktree_roots: &crate::session_workspace::WorktreeRoots,
    workspaces: &[MachineWorkspace],
) -> Vec<PathBuf> {
    worktree_roots
        .all()
        .map(Path::to_path_buf)
        .chain(
            workspaces
                .iter()
                .map(|workspace| PathBuf::from(&workspace.canonical_path)),
        )
        .collect()
}

fn validate_controller_url(value: &str) -> anyhow::Result<()> {
    let url = reqwest::Url::parse(value).context("parsing Machine controller URL")?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "::1" | "localhost"));
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        bail!("remote Machine controller must use https; http is allowed only on loopback");
    }
    Ok(())
}

fn ensure_inbound_command_protocol(command: &MachineCommand, protocol: u16) -> anyhow::Result<()> {
    anyhow::ensure!(
        command.minimum_receive_protocol() <= protocol,
        "Machine command exceeds negotiated protocol"
    );
    Ok(())
}

fn default_display_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Matrix Machine".to_owned())
}

async fn enroll(
    controller_url: &str,
    token: &str,
    public_key: &str,
    encryption_public_key: &str,
    expected_service_id: Option<&str>,
) -> anyhow::Result<String> {
    let endpoint = format!(
        "{}/api/machine/enroll",
        controller_url.trim_end_matches('/')
    );
    let response = reqwest::Client::new()
        .post(endpoint)
        .json(&EnrollmentRequest {
            token,
            public_key,
            encryption_public_key,
        })
        .send()
        .await
        .context("sending Machine enrollment")?
        .error_for_status()
        .context("Machine enrollment rejected")?
        .json::<EnrollmentResponse>()
        .await
        .context("decoding Machine enrollment response")?;
    if let Some(expected) = expected_service_id {
        anyhow::ensure!(
            response.service_id == expected,
            "Matrix Service identity changed during enrollment"
        );
    }
    tracing::info!(
        machine = %response.machine_id,
        fingerprint = %response.fingerprint,
        "Machine identity enrolled"
    );
    Ok(response.machine_id)
}

fn persist_enrolled_machine_id(state_dir: &Path, machine_id: &str) -> anyhow::Result<()> {
    let path = state_dir.join("machine-id");
    std::fs::write(&path, machine_id)
        .with_context(|| format!("writing enrolled Machine id {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("locking enrolled Machine id {}", path.display()))?;
    }
    Ok(())
}

fn load_enrolled_machine_id(state_dir: &Path) -> Option<String> {
    std::fs::read_to_string(state_dir.join("machine-id"))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn resolve_runtime_machine_id(
    cli_machine_id: &str,
    state_dir: &Path,
    enrolled: Option<&str>,
) -> String {
    if let Some(machine_id) = enrolled.filter(|id| !id.is_empty()) {
        return machine_id.to_owned();
    }
    load_enrolled_machine_id(state_dir).unwrap_or_else(|| cli_machine_id.to_owned())
}

async fn controller_connection(config: &ControllerConfig, retry: &mut Backoff) -> Result<()> {
    config.workspaces.reload()?;
    let mut endpoint =
        reqwest::Url::parse(&config.controller_url).context("parsing controller URL")?;
    endpoint
        .set_scheme(if endpoint.scheme() == "https" {
            "wss"
        } else {
            "ws"
        })
        .map_err(|()| anyhow::anyhow!("invalid controller URL scheme"))?;
    endpoint.set_path("/api/machine/connect");
    endpoint.set_query(None);
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let mut request = endpoint.as_str().into_client_request()?;
    let resume_probe =
        transport_headers::probe_effective_managed_resume(&config.components, &config.providers)
            .await;
    transport_headers::attach(
        &mut request,
        resume_probe == crate::machine_broker::ManagedResumeProbe::Supported,
    )?;
    post_edit::attach_upgrade_header(&mut request)?;
    let lane_endpoint = endpoint.clone();
    let (mut socket, response) = reconnect::dial(request, retry.dial_bound()).await?;
    let chunked = response
        .headers()
        .get(crate::machine_transport::HEADER)
        .is_some_and(|value| value == crate::machine_transport::CHUNKED);
    let compressed = chunked
        && response
            .headers()
            .get(crate::machine_transport::COMPRESSION_HEADER)
            .is_some_and(|value| value == crate::machine_transport::DEFLATE);
    let paced = chunked
        && response
            .headers()
            .get(crate::machine_transport::PACING_HEADER)
            .is_some_and(|value| value == crate::machine_transport::CREDIT);
    let stream = chunked
        && response
            .headers()
            .get(crate::machine_transport::STREAM_HEADER)
            .is_some_and(|value| value == crate::machine_transport::STREAM);
    let lane_token = response
        .headers()
        .get(crate::machine_lanes::LANES_HEADER)
        .is_some_and(|value| value == crate::machine_lanes::LANES)
        .then(|| {
            response
                .headers()
                .get(crate::machine_lanes::LANE_TOKEN_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned)
        })
        .flatten()
        .filter(|_| chunked);
    let post_edit_client = post_edit::negotiate_client(&lane_endpoint, &response);
    let challenge = receive_frame(&mut socket).await?;
    let MachineFrame::Challenge {
        challenge_id,
        nonce,
        expires_at_ms,
        proof_version,
    } = challenge
    else {
        bail!("controller did not begin with a challenge");
    };
    if expires_at_ms < unix_ms() {
        bail!("controller challenge already expired");
    }
    let (workspace_snapshot, workspace_identities) = config.workspaces.advertisement();
    let mut hello = MachineHello {
        serialized_accounts: config.providers.admissions.serialized_accounts()?,
        machine_id: config.machine_id.clone(),
        display_name: config.display_name.clone(),
        platform: current_platform(),
        arch: std::env::consts::ARCH.to_owned(),
        connection_mode: if config.local {
            ConnectionMode::LocalUds
        } else {
            ConnectionMode::OutboundTls
        },
        min_protocol: MIN_MACHINE_PROTOCOL_VERSION,
        max_protocol: MACHINE_PROTOCOL_VERSION,
        min_runtime_protocol: crate::runtime_wire::MIN_PROTOCOL_VERSION,
        max_runtime_protocol: crate::runtime_wire::PROTOCOL_VERSION,
        host_build: env!("CARGO_PKG_VERSION").to_owned(),
        challenge_id: Some(challenge_id.clone()),
        challenge_signature: None,
        encryption_public_key: Some(config.providers.encryption_public_key().to_owned()),
        components: collect_inventory(&config.components, config.zed_adapter_socket.as_deref())
            .await,
        plugins: config.providers.inventory_for_hello().await?,
        provider_contracts: Some(cowboy_provider_sdk::ProviderContractInventory::current_machine()),
        plugin_contracts: Some(cowboy_plugin_sdk::PluginContractInventory::current_machine(
            crate::plugin_host::PLUGIN_HOST_SCHEMA_VERSION,
        )),
        workspace_identities,
        workspaces: workspace_snapshot.workspaces,
        workspace_revision: workspace_snapshot.revision,
        workspace_owner: Some(workspace_snapshot.owner),
        capacity: config.capacity.clone(),
        browser: config.browsers.hello_capability_async().await,
        background_commands: Some(config.background_commands.capability()),
    };
    let proof = command_sessions::compute_challenge_proof(
        proof_version,
        &challenge_id,
        &nonce,
        expires_at_ms,
        &hello,
    );
    hello.challenge_signature = Some(config.identity.sign(&proof)?);
    send_frame(&mut socket, &MachineFrame::Hello { hello }).await?;
    let MachineFrame::Welcome {
        protocol,
        heartbeat_interval_ms,
        desired_components,
        ..
    } = receive_frame(&mut socket).await?
    else {
        bail!("controller rejected Machine hello");
    };
    tracing::info!(machine = %config.machine_id, protocol, "Machine controller authenticated");
    if !desired_components.is_empty() {
        let (events, restart_host) =
            command_sessions::reconcile_welcome_components(&config.components, desired_components)
                .await;
        for event in events {
            send_frame(&mut socket, &MachineFrame::Event { event }).await?;
        }
        if restart_host {
            tokio::time::sleep(Duration::from_millis(250)).await;
            std::process::exit(75);
        }
    }
    let runtime = UnixStream::connect(&config.runtime_socket)
        .await
        .with_context(|| {
            format!(
                "connecting Machine broker socket {}",
                config.runtime_socket.display()
            )
        })?;
    let (runtime_reader, runtime_writer) = runtime.into_split();
    let mut runtime_reader = crate::runtime_wire::FrameReader::new(runtime_reader);
    let mut heartbeat =
        tokio::time::interval(Duration::from_millis(heartbeat_interval_ms.max(1_000)));
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
    config
        .background_commands
        .attach_controller_connection(protocol, &event_tx);
    config
        .workflows
        .attach_controller_connection(protocol, &event_tx);
    let _workflow_worker_policy_watcher = command_sessions::spawn_workflow_worker_policy_watcher(
        protocol,
        &config.workflows,
        &config.providers,
        &event_tx,
    );
    command_plugins::spawn_post_welcome_inventory_publish(&config.providers, &event_tx);
    let (plugin_execution, mcp_link) = connection_extensions::McpLink::attach(config);
    // Gateway actions travel only over a negotiated connection.
    let _call_uplink = (protocol >= crate::machine_protocol::MANAGED_CALL_PROTOCOL_VERSION)
        .then(|| config.execution.calls())
        .flatten()
        .map(|calls| calls.attach_with_protocol(event_tx.clone(), protocol));
    let _memory_uplink = (protocol >= crate::machine_protocol::MEMORY_RELAY_PROTOCOL_VERSION)
        .then_some(config.memory_relay.as_ref())
        .flatten()
        .map(|relay| relay.attach_with_protocol(event_tx.clone(), protocol));
    let _provider_auth_watcher = if protocol >= 6 {
        Some(auth_watch::start(Arc::clone(&config.providers), event_tx.clone(), protocol).await?)
    } else {
        None
    };
    let wrap_up_hint::RuntimeWriterChannels {
        reliable_tx: runtime_write_tx,
        hint_tx: hint_runtime_tx,
        diag_tx: diag_runtime_tx,
        task: mut runtime_writer,
    } = wrap_up_hint::spawn_runtime_channels(runtime_writer, MACHINE_FRAME_SEND_TIMEOUT);
    let (login_sessions, login_connection, _browser_uplink) =
        config.attach_browsers(protocol, &event_tx, &lane_endpoint);
    let (socket_sink, mut socket_stream) = socket.split();
    let (controller_write_tx, controller_write_rx) = tokio::sync::mpsc::unbounded_channel();
    let credit = Arc::new(crate::machine_transport::Credit::default());
    let mut controller_writer = tokio::spawn(write_controller_messages(
        socket_sink,
        controller_write_rx,
        (chunked, compressed, paced, stream),
        Some(Arc::clone(&credit)),
    ));
    let lanes = Arc::new(crate::machine_lanes::LaneSet::<Message>::default());
    let (lane_signal_tx, mut lane_signal_rx) = tokio::sync::mpsc::unbounded_channel();
    // Dropped when this connection ends, which ends its lanes.
    let (_lanes_alive, lanes_alive) = tokio::sync::watch::channel(());
    let mut outstanding = crate::machine_lanes::Outstanding::default();
    let mut opener = crate::machine_lanes::Opener::default();
    let lane_features = (chunked, compressed, paced, stream);
    let open_lane = |opener: &mut crate::machine_lanes::Opener| {
        let Some(token) = lane_token.clone() else {
            return;
        };
        if !opener.should_open(lanes.len(), std::time::Instant::now()) {
            return;
        }
        tokio::spawn(run_lane(
            lane_endpoint.clone(),
            token,
            lane_features,
            Arc::clone(&lanes),
            lane_signal_tx.clone(),
            lanes_alive.clone(),
        ));
    };
    heartbeat.tick().await;
    let mut resources_due = tokio::time::Instant::now();
    let mut decoder = crate::machine_transport::Decoder::new((chunked, compressed, paced, stream));
    // Record disconnect and silence even when only one direction fails.
    let connected_at = tokio::time::Instant::now();
    retry.connected(connected_at);
    let mut last_inbound = connected_at;
    let mut liveness_probe = liveness::Probe::default();
    let mut refresh_resume =
        (resume_probe == crate::machine_broker::ManagedResumeProbe::Inconclusive).then(|| {
            transport_headers::spawn_inconclusive_resume_watcher(
                Arc::clone(&config.components),
                Arc::clone(&config.providers),
            )
        });
    let result: anyhow::Result<()> = async {
        loop {
            tokio::select! {
                () = liveness::wait(liveness_probe.deadline()) => {
                    tracing::warn!(reason = "liveness_timeout", inbound_idle_ms = last_inbound.elapsed().as_millis(), "Machine Controller liveness probe timed out; reconnecting");
                    bail!("Controller did not answer the WebSocket liveness probe");
                }
                () = transport_headers::wait_refresh(&mut refresh_resume) => {
                    tracing::info!("worker managed-resume capability confirmed after inconclusive initial probe; reconnecting to refresh capabilities");
                    return Ok(());
                }
                _ = heartbeat.tick() => {
                    if let Some(payload) = liveness_probe.ping(
                        tokio::time::Instant::now(),
                        config.device_config.get(&crate::config::schema::DEVICE_CONTROLLER_PROBE_TIMEOUT),
                    ) {
                        queue_controller_message(&controller_write_tx, Message::Ping(payload.into()))?;
                    }
                    queue_controller_frame(
                        &controller_write_tx,
                        &MachineFrame::Heartbeat { sent_at_ms: unix_ms() },
                    )?;
                    if protocol >= crate::machine_protocol::HOST_RESOURCES_PROTOCOL_VERSION
                        && tokio::time::Instant::now() >= resources_due
                    {
                        resources_due = tokio::time::Instant::now() + HOST_RESOURCES_INTERVAL;
                        if let Some(resources) = host_resources::report(config) {
                            queue_controller_frame(
                                &controller_write_tx,
                                &MachineFrame::Event {
                                    event: MachineEvent::HostResources {
                                        resources,
                                        observed_at_ms: unix_ms(),
                                    },
                                },
                            )?;
                        }
                    }
                    if protocol >= 2
                        && let Some(event) = config.provider_usage.pending_batch()?
                    {
                        queue_controller_frame(
                            &controller_write_tx,
                            &MachineFrame::Event { event },
                        )?;
                    }
                }
                event = event_rx.recv() => {
                    let Some(event) = event else { continue };
                    queue_controller_frame(&controller_write_tx, &MachineFrame::Event { event })?;
                }
                message = socket_stream.next() => {
                    let silent = last_inbound.elapsed();
                    last_inbound = tokio::time::Instant::now();
                    let message = match message {
                        Some(Ok(Message::Binary(bytes))) => {
                            let decoded = decoder.chunk((chunked, compressed), &bytes).await?;
                            if let Some(credit) = decoder.credit() {
                                queue_controller_message(&controller_write_tx, credit)?;
                            }
                            match decoded {
                                Some(text) => Some(Ok(Message::Text(text.into()))),
                                None => continue,
                            }
                        }
                        Some(Ok(Message::Text(text))) => {
                            decoder.text(&text)?;
                            Some(Ok(Message::Text(text)))
                        }
                        other => other,
                    };
                    match message {
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                            let (cause, error) = match &message {
                                Some(Ok(_)) => ("close", String::new()),
                                Some(Err(error)) => ("read_error", error.to_string()),
                                None => ("eof", String::new()),
                            };
                            tracing::warn!(
                                reason = cause,
                                %error,
                                connected_ms = connected_at.elapsed().as_millis(),
                                inbound_idle_ms = silent.as_millis(),
                                "Machine controller WebSocket ended"
                            );
                            return Ok(());
                        }
                        Some(Ok(Message::Ping(value))) => {
                            queue_controller_message(&controller_write_tx, Message::Pong(value))?;
                        }
                        Some(Ok(Message::Pong(payload))) => {
                            liveness_probe.pong(&payload);
                            credit.observe(&payload);
                        }
                        Some(Ok(Message::Text(text))) => {
                            // Large replies grow the lanes too: the Controller
                            // spreads its bulk replies over every open lane.
                            if text.len() >= crate::machine_lanes::LANE_MIN_BYTES {
                                open_lane(&mut opener);
                            }
                            let frame: MachineFrame = serde_json::from_str(&text)
                                .context("parsing Machine controller frame")?;
                            match frame {
                                MachineFrame::Runtime { frame } => {
                                    if let crate::runtime_wire::Frame::ExecutionReply { reply } = &frame {
                                        outstanding.answered(&reply.request_id);
                                    }
                                    let workspace_snapshot = config.workspaces.snapshot();
                                    if let Some(rejection) = reject_untrusted_workspace(
                                        &frame,
                                        &workspace_snapshot.workspaces,
                                        &config.worktree_roots,
                                        Some(&config.execution),
                                    ) {
                                        queue_controller_frame(
                                            &controller_write_tx,
                                            &MachineFrame::Runtime { frame: rejection },
                                        )?;
                                        continue;
                                    }
                                    wrap_up_hint::route_inbound_runtime_frame(
                                        frame,
                                        protocol,
                                        post_edit_client.is_some(),
                                        &runtime_write_tx,
                                        &hint_runtime_tx,
                                    )?;
                                }
                                MachineFrame::Command { command } => {
                                    ensure_inbound_command_protocol(&command, protocol)?;
                                    let Some(command) = connection_extensions::consume(command, config, &event_tx, &mcp_link) else { continue; };
                                    if let MachineCommand::ProviderUsageAck { producer_id, sequence } = &command {
                                        config.provider_usage.acknowledge(producer_id, *sequence)?;
                                        continue;
                                    }
                                    let context = config.command_context(
                                        protocol, &event_tx, &login_sessions, &runtime_write_tx,
                                    );
                                    handle_machine_command(command, context, &plugin_execution);
                                }
                                _ => {}
                            }
                        }
                        Some(Ok(_)) => {}
                    }
                }
                frame = runtime_reader.next() => {
                    let Some(frame) = frame? else {
                        bail!("Machine broker runtime tunnel closed");
                    };
                    let Some(frame) = post_edit::intercept_local_frame(
                        frame,
                        post_edit_client.as_ref(),
                        &diag_runtime_tx,
                    ) else {
                        continue;
                    };
                    let request_id = match &frame {
                        crate::runtime_wire::Frame::ExecutionRequest { request } => {
                            Some(request.request_id.clone())
                        }
                        _ => None,
                    };
                    let text: Arc<str> =
                        serde_json::to_string(&MachineFrame::Runtime { frame })?.into();
                    let Some(request_id) = request_id else {
                        queue_controller_message(&controller_write_tx, Message::Text(text.to_string().into()))?;
                        continue;
                    };
                    outstanding.insert(&request_id, Arc::clone(&text));
                    let message = Message::Text(text.to_string().into());
                    if text.len() < crate::machine_lanes::LANE_MIN_BYTES {
                        queue_controller_message(&controller_write_tx, message)?;
                        continue;
                    }
                    // Bulk: grow the lanes while it lasts; send on one if open.
                    open_lane(&mut opener);
                    if let Err(message) = lanes.send(message, None) {
                        queue_controller_message(&controller_write_tx, message)?;
                    }
                }
                signal = lane_signal_rx.recv() => {
                    let Some(signal) = signal else { continue };
                    match signal {
                        LaneSignal::Opened => opener.opened(),
                        LaneSignal::OpenFailed => opener.opened(),
                        LaneSignal::Text(text) => {
                            if text.len() >= crate::machine_lanes::LANE_MIN_BYTES {
                                open_lane(&mut opener);
                            }
                            let Ok(MachineFrame::Runtime { frame }) = serde_json::from_str(&text) else {
                                continue;
                            };
                            let crate::runtime_wire::Frame::ExecutionReply { reply } = &frame else {
                                continue;
                            };
                            outstanding.answered(&reply.request_id);
                            let workspace_snapshot = config.workspaces.snapshot();
                            if let Some(rejection) = reject_untrusted_workspace(
                                &frame,
                                &workspace_snapshot.workspaces,
                                &config.worktree_roots,
                                Some(&config.execution),
                            ) {
                                queue_controller_frame(
                                    &controller_write_tx,
                                    &MachineFrame::Runtime { frame: rejection },
                                )?;
                                continue;
                            }
                            runtime_write_tx.send(frame).map_err(|_| {
                                anyhow::anyhow!("Machine runtime writer queue closed")
                            })?;
                        }
                        LaneSignal::Failed => {
                            // Replies sent on it may be lost; requests are
                            // idempotent by operation ID, so ask again.
                            let pending = outstanding.pending();
                            tracing::warn!(reason = "bulk_lane_failed", resent = pending.len(), "Machine bulk lane failed; resending unanswered execution requests");
                            for text in pending {
                                queue_controller_message(&controller_write_tx, Message::Text(text.to_string().into()))?;
                            }
                        }
                    }
                }
                written = &mut controller_writer => {
                    match written {
                        Ok(Ok(())) => bail!("Machine controller writer stopped"),
                        Ok(Err(error)) => return Err(error).context("Machine controller writer stopped"),
                        Err(error) => return Err(error).context("Machine controller writer task failed"),
                    }
                }
                written = &mut runtime_writer => {
                    match written {
                        Ok(Ok(())) => bail!("Machine runtime writer stopped"),
                        Ok(Err(error)) => return Err(error).context("Machine runtime writer stopped"),
                        Err(error) => return Err(error).context("Machine runtime writer task failed"),
                    }
                }
            }
        }
    }.await;
    // Revoke queued Plugin effects before cleaning up this connection's I/O.
    drop(plugin_execution);
    // Login tasks belong to this authenticated connection. They cannot promote
    // credentials after it is gone, nor retain each other's channel senders.
    drop(login_connection);
    controller_writer.abort();
    runtime_writer.abort();
    result
}

/// What a bulk lane reports to its primary connection.
enum LaneSignal {
    Opened,
    OpenFailed,
    /// A decoded frame received on a lane.
    Text(String),
    /// The lane ended unexpectedly, so replies sent on it may be lost.
    Failed,
}

/// One bulk lane: an extra WebSocket to the Controller bound to the primary
/// connection by its token. It closes after `LANE_IDLE` without traffic, or
/// when the primary connection ends.
async fn run_lane(
    mut endpoint: reqwest::Url,
    token: String,
    features: (bool, bool, bool, bool),
    lanes: Arc<crate::machine_lanes::LaneSet<Message>>,
    signals: tokio::sync::mpsc::UnboundedSender<LaneSignal>,
    mut alive: tokio::sync::watch::Receiver<()>,
) {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    endpoint.set_path(crate::machine_lanes::LANE_PATH);
    let connected = async {
        let mut request = endpoint.as_str().into_client_request()?;
        let headers = request.headers_mut();
        headers.insert(
            crate::machine_transport::HEADER,
            crate::machine_transport::CHUNKED.parse()?,
        );
        headers.insert(crate::machine_lanes::LANE_TOKEN_HEADER, token.parse()?);
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(15),
            tokio_tungstenite::connect_async(request),
        )
        .await
        .context("opening Machine bulk lane timed out")??;
        anyhow::Ok(socket)
    }
    .await;
    let socket = match connected {
        Ok(socket) => socket,
        Err(error) => {
            tracing::debug!(%error, "Machine bulk lane unavailable");
            let _ = signals.send(LaneSignal::OpenFailed);
            return;
        }
    };
    let id = crate::machine_lanes::next_lane_id();
    let (sink, mut stream) = socket.split();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let credit = Arc::new(crate::machine_transport::Credit::default());
    let mut writer = tokio::spawn(crate::machine_transport::write(
        sink,
        rx,
        features,
        Some(Arc::clone(&credit)),
    ));
    lanes.add(id, tx.clone());
    let _ = signals.send(LaneSignal::Opened);
    tracing::info!(lane = id, lanes = lanes.len(), "Machine bulk lane opened");
    let mut decoder = crate::machine_transport::Decoder::new(features);
    let mut idle_check = tokio::time::interval(Duration::from_secs(5));
    let mut probe = crate::machine_lanes::Probe::new(std::time::Instant::now());
    let failed = loop {
        tokio::select! {
            _ = alive.changed() => break false,
            _ = &mut writer => break true,
            _ = idle_check.tick() => {
                if lanes.idle_for(id).is_some_and(|idle| idle >= crate::machine_lanes::LANE_IDLE) {
                    break false;
                }
                match probe.due(std::time::Instant::now()) {
                    crate::machine_lanes::ProbeAction::Wait => {}
                    crate::machine_lanes::ProbeAction::Send => {
                        let _ = tx.send(Message::Ping(
                            crate::machine_lanes::LANE_PROBE_PAYLOAD.to_vec().into(),
                        ));
                    }
                    crate::machine_lanes::ProbeAction::Failed => {
                        tracing::warn!(lane = id, reason = "liveness_timeout", "Machine bulk lane stopped answering its liveness probe");
                        break true;
                    }
                }
            }
            message = stream.next() => {
                let Some(Ok(message)) = message else { break true };
                probe.received(std::time::Instant::now());
                // Probe replies prove liveness but are not traffic: an
                // otherwise idle lane still closes after LANE_IDLE.
                if !matches!(message, Message::Pong(_)) {
                    lanes.touch(id);
                }
                let text = match message {
                    Message::Binary(bytes) => {
                        let Ok(decoded) = decoder.chunk((features.0, features.1), &bytes).await else {
                            break true;
                        };
                        if let Some(credit) = decoder.credit() {
                            let _ = tx.send(credit);
                        }
                        match decoded {
                            Some(text) => text,
                            None => continue,
                        }
                    }
                    Message::Text(text) => {
                        if decoder.text(&text).is_err() {
                            break true;
                        }
                        text.to_string()
                    }
                    Message::Ping(value) => {
                        let _ = tx.send(Message::Pong(value));
                        continue;
                    }
                    Message::Pong(value) => {
                        credit.observe(&value);
                        continue;
                    }
                    Message::Close(_) => break true,
                    Message::Frame(_) => continue,
                };
                if signals.send(LaneSignal::Text(text)).is_err() {
                    break false;
                }
            }
        }
    };
    lanes.remove(id);
    writer.abort();
    tracing::info!(
        lane = id,
        lanes = lanes.len(),
        failed,
        "Machine bulk lane closed"
    );
    if failed {
        let _ = signals.send(LaneSignal::Failed);
    }
}

async fn publish_provider_auth_observations(
    providers: &Arc<MachinePluginStore>,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    force_inventory: bool,
    protocol: u16,
) {
    let Ok(mut observations) = providers.auth_refresh_observations_async().await else {
        return;
    };
    if protocol >= crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION {
        for (account_id, provider_id, auth_generation, allowed) in observations.removals {
            let _ = events.send(MachineEvent::ProviderCustodyRemoved {
                provider_id,
                account_id,
                auth_generation,
                allowed,
            });
        }
    }
    if !force_inventory
        && observations.candidates.is_empty()
        && observations.failed_provider_ids.is_empty()
    {
        return;
    }
    let mut pending = BTreeMap::new();
    let mut refresh_events = Vec::new();
    // Only a new observation is worth publishing: an incomplete projection,
    // a fresh probe result, or a candidate. A rejected candidate that is still
    // backing off was already reported as Failed.
    let mut changed = force_inventory || !observations.failed_provider_ids.is_empty();
    for (index, candidate) in observations.candidates.into_iter().enumerate() {
        if !candidate.account_id.is_default()
            && protocol < crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION
        {
            continue;
        }
        let native_identity = match command_provider_auth::probe_account_refresh(
            providers, &candidate, protocol,
        )
        .await
        {
            None => continue,
            Some(result) => match result {
                // Older Controllers refuse default-account identity evidence.
                Ok(identity) => identity.filter(|_| {
                    !candidate.account_id.is_default()
                        || protocol
                            >= crate::machine_protocol::PORTABLE_SUBSCRIPTION_PROTOCOL_VERSION
                }),
                Err(error) => {
                    observations
                        .failed_provider_ids
                        .insert((candidate.account_id.clone(), candidate.provider_id.clone()));
                    if crate::machine_plugins::refresh_backing_off(&error) {
                        tracing::debug!(provider = %candidate.provider_id, "rejected credential refresh is backing off");
                    } else {
                        // Republished as Failed so the Controller can repair it;
                        // only its first rejection is a warning.
                        changed = true;
                        crate::machine_plugins::log_refresh_rejection(
                            &candidate.provider_id,
                            &error,
                        );
                    }
                    continue;
                }
            },
        };
        changed = true;
        pending.insert(
            (candidate.account_id.clone(), candidate.provider_id.clone()),
            candidate.expected_generation,
        );
        let request_id = format!(
            "provider-auth-refresh-{}-{}-{index}",
            std::process::id(),
            unix_ms()
        );
        refresh_events.push(MachineEvent::ProviderAuthRefreshCandidate {
            native_identity,
            request_id,
            provider_id: candidate.provider_id,
            account_id: candidate.account_id,
            expected_generation: candidate.expected_generation,
            provider_version: candidate.provider_version,
            generation_digest: candidate.generation_digest,
            auth_contract_fingerprint: candidate.auth_contract_fingerprint,
            portable_schema: candidate.bundle.portable_schema,
            auth_method: candidate.bundle.method_id,
            bundle: candidate.bundle.values,
        });
    }
    if !changed {
        return;
    }
    if let Err(error) = providers
        .publish_inventory_with(|mut plugins| {
            for plugin in &mut plugins {
                // PluginInventory's legacy auth fields describe only the default account.
                let scope = (
                    crate::provider_account::ProviderAccountId::default(),
                    plugin.plugin_id.clone(),
                );
                if observations.failed_provider_ids.contains(&scope) && !pending.contains_key(&scope)
                {
                    plugin.materialization_state = ProviderMaterializationState::Failed;
                    plugin.detail = Some(
                        "Provider runtime credentials are incomplete; restoring the authoritative Service generation."
                            .to_owned(),
                    );
                } else if pending
                    .get(&scope)
                    .copied()
                    .is_some_and(|generation| plugin.auth_generation == Some(generation))
                {
                    plugin.materialization_state = ProviderMaterializationState::Applying;
                    plugin.detail = Some(
                        "Provider credential refresh is awaiting Service compare-and-swap reconciliation."
                            .to_owned(),
                    );
                }
            }
            publish_auth_refresh_events(events, plugins, refresh_events, protocol);
        })
        .await
    {
        tracing::warn!(
            %error,
            "could not publish credential reconciliation inventory"
        );
    }
}

fn publish_auth_refresh_events(
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    plugins: Vec<crate::machine_protocol::PluginInventory>,
    refresh_events: Vec<MachineEvent>,
    protocol: u16,
) {
    let _ = events.send(MachineEvent::PluginInventory {
        plugins,
        observed_at_ms: unix_ms(),
    });
    // The Controller validates a candidate against the last advertised Plugin
    // generation. Publish that generation first, and never overwrite a fast
    // reconciliation receipt with a later, stale Applying inventory.
    for event in refresh_events {
        if matches!(&event, MachineEvent::ProviderAuthRefreshCandidate { account_id, .. }
            if !account_id.is_default() && protocol < crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION)
        {
            continue;
        }
        let _ = events.send(event);
    }
}

async fn collect_inventory(
    store: &ComponentStore,
    zed_adapter_socket: Option<&std::path::Path>,
) -> Vec<ComponentInventory> {
    let disabled = disabled_provider_slots();
    let mut inventory = vec![ComponentInventory {
        id: ComponentId {
            kind: ComponentKind::MachineHost,
            slot: String::new(),
        },
        state: ComponentState::Active,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        generation: env!("CARGO_PKG_VERSION").to_owned(),
        digest: String::new(),
        rollback_generation: None,
        active_leases: 1,
        auth: None,
        detail: None,
        update: None,
        superseded_by: None,
    }];
    let mut managed = store.active().unwrap_or_default();
    managed.retain(|(component, _)| {
        !matches!(
            component.id.kind,
            ComponentKind::ProviderAdapter | ComponentKind::ProviderCli
        ) || !disabled.contains(&component.id.slot)
    });
    let has_managed_acp = managed
        .iter()
        .any(|(component, _)| component.id.kind == ComponentKind::AcpRuntime);
    inventory.extend(managed.into_iter().map(|(component, _)| {
        let rollback_generation = store.rollback_generation(&component);
        ComponentInventory {
            id: component.id,
            state: ComponentState::Active,
            version: component.version,
            generation: component.generation,
            digest: component.digest,
            rollback_generation,
            active_leases: 0,
            auth: None,
            detail: None,
            update: None,
            superseded_by: None,
        }
    }));
    if !has_managed_acp {
        inventory.push(bootstrap_acp_inventory(store.bootstrap_acp_generation()));
    }
    for slot in crate::plugin_runtime_args::occupancy_slots() {
        if disabled.iter().any(|disabled| disabled == slot) {
            continue;
        }
        let Some(command) = crate::plugin_runtime_args::cli_command_for_slot(slot) else {
            continue;
        };
        let output = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::process::Command::new(command)
                .arg("--version")
                .kill_on_drop(true)
                .output(),
        )
        .await;
        let (state, version, detail) = match output {
            Ok(Ok(output)) if output.status.success() => (
                ComponentState::Active,
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
                None,
            ),
            Ok(Ok(output)) => (
                ComponentState::Failed,
                String::new(),
                Some(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
            ),
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                (ComponentState::Missing, String::new(), None)
            }
            Ok(Err(error)) => (
                ComponentState::Failed,
                String::new(),
                Some(error.to_string()),
            ),
            Err(_) => (
                ComponentState::Failed,
                String::new(),
                Some("version probe timed out".to_owned()),
            ),
        };
        let kind = ComponentKind::ProviderCli;
        let (auth, auth_detail) = match crate::plugin_runtime_args::cli_auth_for_slot(slot) {
            Some(auth) if auth.kind.is_exit() => (probe_exit_auth(command, &auth.argv).await, None),
            Some(auth) if auth.rules.is_some() => command_provider_auth::probe_declared_auth(
                auth.rules.as_ref().expect("guarded cli auth rules"),
            ),
            Some(auth) => (
                AuthState::Unsupported,
                Some(format!(
                    "unsupported CLI auth probe: {}",
                    auth.kind.as_str()
                )),
            ),
            None => (AuthState::Unsupported, None),
        };
        if let Some(existing) = inventory
            .iter_mut()
            .find(|component| component.id.kind == kind && component.id.slot == slot)
        {
            existing.auth = Some(auth);
            existing.detail = auth_detail.or(existing.detail.take());
            continue;
        }
        inventory.push(ComponentInventory {
            id: ComponentId {
                kind,
                slot: slot.to_owned(),
            },
            state,
            version,
            generation: String::new(),
            digest: String::new(),
            rollback_generation: None,
            active_leases: 0,
            auth: Some(auth),
            detail: auth_detail.or(detail),
            update: None,
            superseded_by: None,
        });
    }
    inventory.push(probe_zed_inventory(zed_adapter_socket).await);
    for detect in crate::plugin_runtime_args::path_detect() {
        // CLI-only occupants already report through npm/component inventory.
        // Adapter binaries are the PATH fallback for package-less Machines.
        if detect.args.is_some() {
            continue;
        }
        let Some(slot) = crate::plugin_runtime_args::adapter_slot_for_provider(detect.plugin_id)
        else {
            continue;
        };
        if disabled.iter().any(|disabled| disabled == slot) {
            continue;
        }
        if inventory.iter().any(|component| {
            component.id.kind == ComponentKind::ProviderAdapter && component.id.slot == slot
        }) {
            continue;
        }
        let output = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::process::Command::new(detect.command)
                .arg("--version")
                .kill_on_drop(true)
                .output(),
        )
        .await;
        let (state, version, detail) = match output {
            Ok(Ok(output)) if output.status.success() => (
                ComponentState::Active,
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
                Some("bootstrap adapter".to_owned()),
            ),
            Ok(Ok(output)) => (
                ComponentState::Failed,
                String::new(),
                Some(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
            ),
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                (ComponentState::Missing, String::new(), None)
            }
            Ok(Err(error)) => (
                ComponentState::Failed,
                String::new(),
                Some(error.to_string()),
            ),
            Err(_) => (
                ComponentState::Failed,
                String::new(),
                Some("version probe timed out".to_owned()),
            ),
        };
        inventory.push(ComponentInventory {
            id: ComponentId {
                kind: ComponentKind::ProviderAdapter,
                slot: slot.to_owned(),
            },
            state,
            version,
            generation: String::new(),
            digest: String::new(),
            rollback_generation: None,
            active_leases: 0,
            auth: None,
            detail,
            update: None,
            superseded_by: None,
        });
    }
    for (plugin_id, origin) in crate::plugin_runtime_args::loopback_plugins() {
        if disabled.iter().any(|slot| slot == plugin_id) {
            continue;
        }
        let gateway_ready = loopback_gateway_ready(origin).await;
        let catalog_ready = !crate::plugin_runtime_args::loopback_requires_catalog(plugin_id)
            || crate::plugin_runtime_args::available_loopback_catalog(plugin_id).is_some();
        let needs_shell = crate::plugin_runtime_args::isolated_shell(plugin_id);
        let shell_ready = !needs_shell || crate::claude_shell::available(plugin_id);
        inventory.push(ComponentInventory {
            id: ComponentId {
                kind: ComponentKind::ProviderAdapter,
                slot: plugin_id.to_owned(),
            },
            state: if gateway_ready && catalog_ready && shell_ready {
                ComponentState::Active
            } else {
                ComponentState::Missing
            },
            version: String::new(),
            generation: String::new(),
            digest: String::new(),
            rollback_generation: None,
            active_leases: 0,
            auth: None,
            detail: Some(if needs_shell && !shell_ready {
                "requires an executable absolute bash or zsh path".to_owned()
            } else {
                crate::plugin_runtime_args::loopback_detail(plugin_id)
                    .unwrap_or("isolated loopback gateway")
                    .to_owned()
            }),
            update: None,
            superseded_by: None,
        });
    }
    apply_npm_release_status(&mut inventory).await;
    inventory
}

async fn loopback_gateway_ready(origin: &str) -> bool {
    tokio::time::timeout(
        Duration::from_millis(500),
        reqwest::Client::new()
            .get(format!("{origin}/healthz"))
            .send(),
    )
    .await
    .is_ok_and(|result| result.is_ok_and(|response| response.status().is_success()))
}

fn bootstrap_acp_inventory(generation: &str) -> ComponentInventory {
    ComponentInventory {
        id: ComponentId {
            kind: ComponentKind::AcpRuntime,
            slot: String::new(),
        },
        state: ComponentState::Active,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        generation: generation.to_owned(),
        digest: String::new(),
        rollback_generation: None,
        active_leases: 0,
        auth: None,
        detail: Some("bootstrap generation".to_owned()),
        update: None,
        superseded_by: None,
    }
}

static NPM_UPDATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn npm_component_kind(kind: &ComponentKind) -> Option<&'static str> {
    match kind {
        ComponentKind::ProviderCli => Some("provider_cli"),
        ComponentKind::ProviderAdapter => Some("provider_adapter"),
        _ => None,
    }
}

fn npm_package_for_component(id: &ComponentId) -> Option<&'static str> {
    crate::plugin_runtime_args::npm_package_for_component(npm_component_kind(&id.kind)?, &id.slot)
}

fn executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        std::fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn npm_script_shell_with(
    path: Option<&std::ffi::OsStr>,
    usable: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path) = path {
        for directory in std::env::split_paths(path) {
            let candidate = directory.join("sh");
            if usable(&candidate) {
                return Some(candidate);
            }
        }
    }
    // NixOS does not provide /bin/sh. Its system profile is a stable,
    // generation-independent path; the remaining candidates cover ordinary
    // Linux and macOS Machine hosts.
    [
        "/run/current-system/sw/bin/sh",
        "/bin/sh",
        "/usr/bin/sh",
        "/usr/local/bin/sh",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|candidate| usable(candidate))
}

fn npm_script_shell() -> Option<PathBuf> {
    npm_script_shell_with(std::env::var_os("PATH").as_deref(), executable_file)
}

async fn apply_npm_release_status(inventory: &mut [ComponentInventory]) {
    let (installed, outdated) = tokio::join!(
        npm_json(&["list", "--global", "--depth=0", "--json"]),
        npm_json(&["outdated", "--global", "--json"]),
    );
    let Some(installed) = installed else {
        return;
    };
    let Some(dependencies) = installed
        .get("dependencies")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    let Some(outdated) = outdated.as_ref().and_then(serde_json::Value::as_object) else {
        // A successful install probe is not evidence that the registry check
        // succeeded. Keep freshness unknown rather than claiming everything is
        // current after an offline or timed-out `npm outdated`.
        return;
    };
    let checked_at_ms = unix_ms();
    for component in inventory {
        let Some(package) = npm_package_for_component(&component.id) else {
            continue;
        };
        let Some(current) = dependencies
            .get(package)
            .and_then(|value| value.get("version"))
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let latest = outdated
            .get(package)
            .and_then(|value| value.get("latest"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or(current);
        component.update = Some(ComponentUpdate {
            latest_version: latest.to_owned(),
            available: current != latest,
            source: "npm registry".to_owned(),
            checked_at_ms,
            installable: true,
        });
    }
}

fn npm_update_is_confirmed_by_inventory(
    id: &ComponentId,
    inventory: &[ComponentInventory],
) -> bool {
    inventory.iter().any(|component| {
        component.id == *id
            && !component.version.is_empty()
            && component.update.as_ref().is_some_and(|update| {
                update.installable
                    && !update.available
                    && !update.latest_version.is_empty()
                    && update.source == "npm registry"
            })
    })
}

async fn update_npm_component(id: &ComponentId) -> anyhow::Result<()> {
    let package = npm_package_for_component(id).context("component has no npm update channel")?;
    let script_shell =
        npm_script_shell().context("npm update requires an executable POSIX shell")?;
    let _guard = NPM_UPDATE_LOCK.lock().await;
    let status = tokio::time::timeout(
        Duration::from_secs(180),
        tokio::process::Command::new("npm")
            .args(["install", "--global", "--no-audit", "--no-fund"])
            .arg(format!("--script-shell={}", script_shell.display()))
            .arg(format!("{package}@latest"))
            .env("NO_UPDATE_NOTIFIER", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("npm update timed out")??;
    if status.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&status.stderr).trim().to_owned();
        bail!(if detail.is_empty() {
            "npm update failed".to_owned()
        } else {
            detail
        })
    }
}

async fn npm_json(args: &[&str]) -> Option<serde_json::Value> {
    let output = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new("npm")
            .args(args)
            .env("NO_UPDATE_NOTIFIER", "1")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    // `npm outdated` deliberately exits non-zero when updates exist, so its
    // JSON stdout is authoritative regardless of the process status.
    serde_json::from_slice(&output.stdout).ok()
}

async fn probe_zed_inventory(socket: Option<&std::path::Path>) -> ComponentInventory {
    let mut component = ComponentInventory {
        id: ComponentId {
            kind: ComponentKind::ZedServer,
            slot: "zed".to_owned(),
        },
        state: ComponentState::Missing,
        version: String::new(),
        generation: String::new(),
        digest: String::new(),
        rollback_generation: None,
        active_leases: 0,
        auth: None,
        detail: Some("Matrix Zed adapter is not configured".to_owned()),
        update: None,
        superseded_by: None,
    };
    let Some(socket) = socket else {
        return component;
    };
    let probe = tokio::time::timeout(Duration::from_secs(3), async {
        let stream = UnixStream::connect(socket).await?;
        let (reader, mut writer) = stream.into_split();
        writer.write_all(b"{\"type\":\"health\"}\n").await?;
        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line).await?;
        Ok::<_, anyhow::Error>(serde_json::from_str::<serde_json::Value>(&line)?)
    })
    .await;
    match probe {
        Ok(Ok(value))
            if value.get("type").and_then(serde_json::Value::as_str) == Some("health") =>
        {
            component.state = ComponentState::Active;
            component.version = value
                .get("zed_version")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            component.detail = Some("Matrix isolated Zed integration".to_owned());
        }
        Ok(Ok(_)) => {
            component.state = ComponentState::Failed;
            component.detail = Some("Zed adapter returned an invalid health response".to_owned());
        }
        Ok(Err(error)) => {
            component.state = ComponentState::Failed;
            component.detail = Some(error.to_string());
        }
        Err(_) => {
            component.state = ComponentState::Failed;
            component.detail = Some("Zed adapter health probe timed out".to_owned());
        }
    }
    component
}

async fn probe_exit_auth(command: &str, args: &[&str]) -> AuthState {
    match tokio::time::timeout(
        Duration::from_secs(3),
        tokio::process::Command::new(command)
            .args(args)
            .kill_on_drop(true)
            .output(),
    )
    .await
    {
        Ok(Ok(output)) if output.status.success() => AuthState::SignedIn,
        Ok(Ok(_)) => AuthState::SignedOut,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => AuthState::Unsupported,
        Ok(Err(_)) | Err(_) => AuthState::Error,
    }
}

struct MachineCommandContext {
    protocol: u16,
    execution_manager: Arc<execution::Manager>,
    background_commands: Arc<crate::background_commands::Manager>,
    workflows: Arc<crate::workflows::Manager>,
    service_id: Option<String>,
    machine_id: String,
    plugin_operation_admission: bool,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    components: Arc<ComponentStore>,
    providers: Arc<MachinePluginStore>,
    browsers: Arc<crate::machine_browser::BrowserManager>,
    zed_adapter_socket: Option<PathBuf>,
    code_adapter_socket: Option<PathBuf>,
    worktree_roots: crate::session_workspace::WorktreeRoots,
    workspaces: Arc<WorkspaceConfig>,
    login_sessions: LoginSessions,
    runtime_commands: tokio::sync::mpsc::UnboundedSender<crate::runtime_wire::Frame>,
    durable_state: crate::machine_broker::DurableStateView,
}

fn provider_auth_roll_target(
    receipt: &crate::machine_plugins::PluginInventoryReceipt,
    action: crate::machine_protocol::ProviderAuthAction,
) -> Option<String> {
    // Workers reload only when the credentials they read actually changed:
    // a refresh written by this Machine's own Provider is already shared by
    // every worker, and rolling every session for it (every 8 hours for
    // Claude) restarted dozens of idle native runtimes at once.
    // A new wipe always rolls the account's workers: a live worker may still
    // hold the wiped credential (in its environment or memory).
    let wiped = action == crate::machine_protocol::ProviderAuthAction::Wipe;
    (receipt.auth_generation_advanced && (wiped || receipt.runtime_changed))
        .then(|| receipt.provider_id.clone())
}

fn handle_machine_command(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    // Each family owns its arms verbatim; this match only routes, so the
    // compiler still proves every command reaches exactly one family.
    match command {
        command @ (MachineCommand::QueryAccountAdmission { .. }
        | MachineCommand::StopAccountAdmission { .. }) => {
            command_login::account_admission(command, context)
        }
        MachineCommand::PrepareColocatedWorkspace {
            request_id,
            pending,
        } => {
            tokio::spawn(crate::colocated_workspace::prepare(
                context.protocol,
                context.machine_id,
                request_id,
                pending,
                context.worktree_roots,
                context.workspaces.snapshot().workspaces,
                context.events,
            ));
        }
        command @ (MachineCommand::AdvanceSessionAgent { .. }
        | MachineCommand::QuerySessionAgent { .. }
        | MachineCommand::AbortSessionAgentAdvance { .. }
        | MachineCommand::AttestExistingColocated { .. }) => {
            command_session_agents::handle(command, context)
        }
        command @ (MachineCommand::Execution { .. }
        | MachineCommand::CodeBufferNavigation { .. }
        | MachineCommand::CodeBufferSync { .. }
        | MachineCommand::Projects { .. }
        | MachineCommand::QueryWorkerExit { .. }
        | MachineCommand::AccountSandboxFence { .. }
        | MachineCommand::AccountSandboxRemove { .. }
        | MachineCommand::PurgeNativeConversation { .. }
        | MachineCommand::BackgroundCommand { .. }
        | MachineCommand::Workflow { .. }
        | MachineCommand::AdapterRequest { .. }
        | MachineCommand::InvokePluginHost { .. }
        | MachineCommand::Reconcile { .. }) => {
            command_sessions::handle(command, context, execution)
        }
        command @ (MachineCommand::RecoverTelemetryBinding { .. }
        | MachineCommand::QueryTelemetryRecovery { .. }
        | MachineCommand::QueryTelemetryRecoveryAudit { .. }
        | MachineCommand::ExportBoundTelemetry { .. }
        | MachineCommand::CommitTelemetryBinding { .. }
        | MachineCommand::QueryTelemetryBinding { .. }) => {
            command_telemetry::handle(command, context, execution)
        }
        command @ (MachineCommand::QueryPluginUninstallRecovery { .. }
        | MachineCommand::UninstallPluginStep { .. }
        | MachineCommand::QueryPluginUninstallStep { .. }
        | MachineCommand::RefreshInventory { .. }
        | MachineCommand::ObservePluginInstallation { .. }
        | MachineCommand::QueryPluginInstallStep { .. }
        | MachineCommand::InstallPluginStep { .. }
        | MachineCommand::InstallPlugin { .. }
        | MachineCommand::UninstallPlugin { .. }
        | MachineCommand::ReactivatePlugin { .. }
        | MachineCommand::UpdateNpmComponent { .. }) => {
            command_plugins::handle(command, context, execution)
        }
        command @ (MachineCommand::ApplyProviderAuth { .. }
        | MachineCommand::FinalizeProviderAuthCandidate { .. }
        | MachineCommand::QueryNativeProfile { .. }
        | MachineCommand::ExportNativeLogin { .. }
        | MachineCommand::CollectNativeUsage { .. }
        | MachineCommand::ConsumeNativeReset { .. }
        | MachineCommand::PrepareNativeBinding { .. }) => {
            command_provider_auth::handle(command, context, execution)
        }
        command @ (MachineCommand::QueryLoginStop { .. }
        | MachineCommand::NativeLogout { .. }
        | MachineCommand::BeginNativeLogin { .. }
        | MachineCommand::BeginLogin { .. }
        | MachineCommand::CancelLogin { .. }
        | MachineCommand::CancelLoginRequest { .. }
        | MachineCommand::SubmitLoginCode { .. }) => command_login::handle(command, context),
        command @ MachineCommand::Browser { .. } => command_browser::handle(command, context),
        command @ MachineCommand::CollectPortableUsage { .. } => {
            command_provider_auth::portable_usage(command, context, execution);
        }
        command @ MachineCommand::ConsumePortableReset { .. } => {
            command_provider_auth::portable_reset(command, context, execution);
        }
        command @ MachineCommand::RenewPortableCredential { .. } => {
            command_provider_auth::portable_renewal(command, context, execution);
        }
        command @ MachineCommand::TranslatePortableBlocks { .. } => {
            command_provider_auth::portable_translation(command, context, execution);
        }
        MachineCommand::ProviderUsageAck { .. }
        | MachineCommand::ManagedCallReply { .. }
        | MachineCommand::MemoryRelay { .. }
        | MachineCommand::MemoryRelayReply { .. }
        | MachineCommand::McpTransport { .. } => {
            // Connection-local dispatch already consumed these commands.
        }
    }
}

fn provider_for_component(id: &ComponentId) -> Option<&'static str> {
    crate::plugin_runtime_args::provider_for_adapter_slot(&id.slot)
}

fn component_requires_host_restart(kind: &ComponentKind) -> bool {
    matches!(
        kind,
        ComponentKind::MachineHost
            | ComponentKind::AcpRuntime
            | ComponentKind::ProviderAdapter
            | ComponentKind::ProviderCli
            | ComponentKind::ManagedNode
    )
}

fn accepted_component_restart(requested: bool, events: &[MachineEvent]) -> bool {
    requested
        && events
            .iter()
            .any(|event| matches!(event, MachineEvent::CommandResult { accepted: true, .. }))
}

struct AdapterRequestContext {
    observer_grant: Option<Arc<crate::managed_calls::host::LiveGrant>>,
    providers: Arc<MachinePluginStore>,
    zed_adapter_socket: Option<PathBuf>,
    code_adapter_socket: Option<PathBuf>,
    worktree_roots: crate::session_workspace::WorktreeRoots,
    workspaces: Vec<MachineWorkspace>,
    root_identities: workspace_identity::SharedRootIdentities,
    session_identities: workspace_identity::SharedSessionRootIdentities,
    session_workspaces: Arc<WorkspaceConfig>,
    workspace_incarnation: Option<String>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    durable_state: crate::machine_broker::DurableStateView,
}

async fn run_adapter_request(
    request_id: String,
    adapter: String,
    payload: serde_json::Value,
    context: AdapterRequestContext,
) {
    let AdapterRequestContext {
        observer_grant,
        providers,
        zed_adapter_socket,
        code_adapter_socket,
        worktree_roots,
        workspaces,
        root_identities,
        session_identities,
        session_workspaces,
        workspace_incarnation,
        events,
        durable_state,
    } = context;
    // A carried root identity is checked first, before decoding, path admission
    // or any read. Refusal here touches no file and cancels no request the Code
    // adapter has already started. Only an ended observation is typed as such.
    if let Some(incarnation) = &workspace_incarnation
        && let Err(refusal) =
            verify_workspace_incarnation(&adapter, &payload, &root_identities, incarnation)
    {
        // Operators need to see which advertised root ended an observation;
        // the response itself carries only a closed reason.
        tracing::warn!(
            adapter = adapter,
            root = payload.get("root").and_then(serde_json::Value::as_str),
            changed = refusal.is_changed(),
            detail = %refusal.detail(),
            "refused a Code read"
        );
        let _ = events.send(MachineEvent::AdapterResponse {
            request_id,
            accepted: false,
            payload: None,
            detail: Some(refusal.detail().to_owned()),
            refusal: refusal
                .is_changed()
                .then_some(crate::machine_protocol::AdapterRefusal::WorkspaceRootIdentityChanged),
        });
        return;
    }
    // Session envelopes are consumed by the Machine, never forwarded to
    // Plugin/native adapters. Apply core Code's trusted-root admission first.
    let mut session_read = None;
    let result = async {
        if adapter == crate::machine_protocol::code_observer::ADAPTER {
            anyhow::ensure!(workspace_incarnation.is_none(), "mixed root identities");
            #[cfg(target_os = "linux")]
            return observation::handle(
                payload,
                &session_workspaces,
                &worktree_roots,
                observer_grant.as_ref(),
            )
            .await;
            #[cfg(not(target_os = "linux"))]
            {
                let _ = observer_grant;
                anyhow::bail!("code observation is unavailable on this Machine");
            }
        }
        let payload = if adapter == crate::machine_protocol::session_code::ADAPTER {
            anyhow::ensure!(workspace_incarnation.is_none(), "mixed root identities");
            match session_code::admit(payload, &session_workspaces, &worktree_roots)? {
                session_code::Envelope::Reply(reply) => return Ok(reply),
                session_code::Envelope::Read {
                    operation,
                    root,
                    incarnation,
                } => {
                    session_read = Some((root, incarnation));
                    operation
                }
            }
        } else {
            payload
        };
        if adapter == crate::generation_retention::UNINSTALLED_ADAPTER {
            let request: crate::generation_retention::UninstalledRequest =
                serde_json::from_value(payload)
                    .context("decoding uninstalled generation retention request")?;
            anyhow::ensure!(request.is_valid(), "invalid generation retention request");
            let mut referenced = request.referenced;
            for (plugin_id, digests) in resident_provider_generations(&durable_state)? {
                referenced.entry(plugin_id).or_default().extend(digests);
            }
            let outcomes = providers
                .retire_uninstalled_generations(&referenced, &request.skip)
                .await?;
            for outcome in &outcomes {
                tracing::info!(
                    plugin = %outcome.plugin_id,
                    retired = outcome.retired.len(),
                    freed_bytes = outcome.freed_bytes,
                    "retired uninstalled Plugin generations"
                );
            }
            return serde_json::to_value(outcomes).context("encoding generation retention");
        }
        if matches!(
            adapter.as_str(),
            crate::generation_retention::AUTH_ADAPTER
                | crate::generation_retention::NAMED_ACCOUNT_AUTH_ADAPTER
        ) {
            return auth_retention::handle(&adapter, payload, &providers, &durable_state).await;
        }
        if adapter == crate::generation_retention::ADAPTER {
            let request: crate::generation_retention::Request =
                serde_json::from_value(payload).context("decoding generation retention request")?;
            anyhow::ensure!(request.is_valid(), "invalid generation retention request");
            let mut referenced = request.referenced;
            if let Some(resident) =
                resident_provider_generations(&durable_state)?.remove(&request.plugin_id)
            {
                referenced.extend(resident);
            }
            let outcome = providers
                .retire_generations(&request.plugin_id, &referenced)
                .await?;
            if !outcome.retired.is_empty() {
                tracing::info!(
                    plugin = %outcome.plugin_id,
                    retired = outcome.retired.len(),
                    freed_bytes = outcome.freed_bytes,
                    "retired unreferenced Plugin generations"
                );
            }
            return serde_json::to_value(outcome).context("encoding generation retention");
        }
        if matches!(
            adapter.as_str(),
            "provider-cache-status" | "provider-cache-revoke"
        ) {
            return crate::deepseek_cache::handle_adapter_request(&adapter, payload).await;
        }
        if adapter == "durable-state" {
            return durable_state_reply(&payload, &durable_state);
        }
        if adapter == "workspace" {
            let mut request: crate::session_workspace::PrepareWorkspaceRequest =
                serde_json::from_value(payload)
                    .context("decoding workspace preparation request")?;
            validate_session_workspace_root(&request.root, &workspaces)?;
            let root = worktree_roots
                .for_source(&request.session_id, Path::new(&request.root))?
                .to_path_buf();
            if let Some(base) = &request.base_session_id {
                request.base_worktree = Some(
                    worktree_roots
                        .for_source(base, Path::new(&request.root))?
                        .join(base),
                );
            }
            return serde_json::to_value(crate::session_workspace::prepare(request, &root).await?)
                .context("encoding prepared workspace");
        }
        validate_adapter_workspace(&payload, &workspaces, &worktree_roots)?;
        if adapter == "workspace-extension" {
            use std::os::unix::fs::MetadataExt as _;
            let mut request: crate::workspace_extensions::Request =
                serde_json::from_value(payload.clone()).context("invalid extension request")?;
            let root = PathBuf::from(&request.root).canonicalize()?;
            anyhow::ensure!(
                workspace_path_allowed(&root, &workspaces, &worktree_roots),
                "extension workspace unavailable"
            );
            let original_path = request.root.clone();
            let before = root.metadata()?;
            request.root = root
                .to_str()
                .context("invalid extension workspace path")?
                .to_owned();
            let response = providers.extension_request(request).await;
            let after = root.metadata()?;
            anyhow::ensure!(
                before.dev() == after.dev()
                    && before.ino() == after.ino()
                    && PathBuf::from(original_path).canonicalize()? == root,
                "extension workspace changed"
            );
            if let Some(incarnation) = &workspace_incarnation {
                anyhow::ensure!(
                    verify_workspace_incarnation(&adapter, &payload, &root_identities, incarnation)
                        .is_ok(),
                    "extension workspace changed"
                );
            }
            return serde_json::to_value(response).context("encoding extension response");
        }
        if adapter != "code" && adapter != crate::machine_protocol::session_code::ADAPTER {
            let legacy = crate::machine_code_plugins::is_zed_adapter(&adapter)
                .then_some(zed_adapter_socket.as_deref())
                .flatten();
            return providers.code_request(&adapter, &payload, legacy).await;
        }
        let socket =
            code_adapter_socket.context("Code adapter is not configured on this Machine")?;
        let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(&socket))
            .await
            .context("Zed adapter connect timed out")??;
        let (read, mut write) = stream.into_split();
        use tokio::io::AsyncWriteExt as _;
        write.write_all(payload.to_string().as_bytes()).await?;
        write.write_all(b"\n").await?;
        write.shutdown().await?;
        let mut line = String::new();
        tokio::time::timeout(
            Duration::from_secs(35),
            tokio::io::BufReader::new(read).read_line(&mut line),
        )
        .await
        .context("Machine adapter response timed out")??;
        let response: serde_json::Value =
            serde_json::from_str(&line).context("decoding Machine adapter response")?;
        if response.get("ok").and_then(serde_json::Value::as_bool) == Some(false) {
            bail!(
                "{}",
                response
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("adapter rejected request")
            );
        }
        Ok(response.get("value").cloned().unwrap_or(response))
    }
    .await;
    let result = if let Some((root, incarnation)) = session_read {
        if session_identities.lock().verify(&root, &incarnation) {
            result
        } else {
            Err(anyhow::anyhow!("Session root changed"))
        }
    } else {
        result
    };
    let event = match result {
        Ok(payload) => MachineEvent::AdapterResponse {
            request_id,
            accepted: true,
            payload: Some(payload),
            detail: None,
            refusal: None,
        },
        Err(error) => MachineEvent::AdapterResponse {
            request_id,
            accepted: false,
            payload: None,
            detail: Some(format!("{error:#}")),
            refusal: crate::machine_code_plugins::post_edit_refusal(&adapter, &error),
        },
    };
    let _ = events.send(event);
}

fn validate_session_workspace_root(
    value: &str,
    workspaces: &[MachineWorkspace],
) -> anyhow::Result<()> {
    let canonical = PathBuf::from(value)
        .canonicalize()
        .with_context(|| format!("canonicalizing session workspace {value}"))?;
    // A Cowboy-owned registry keeps the identity a project was registered
    // under; a later storage move can leave that path as an alias. Accept it
    // exactly as execution preparation does, by its current physical root.
    if !workspaces.iter().any(|workspace| {
        canonical == Path::new(&workspace.canonical_path)
            || Path::new(&workspace.canonical_path)
                .canonicalize()
                .is_ok_and(|root| root == canonical && root.is_dir())
    }) {
        bail!("session workspace is not an advertised Machine root");
    }
    Ok(())
}

/// Only the closed core Code reader carries a root identity, and only for its
/// own declared root. Any other adapter, a missing root or a structurally
/// invalid value is refused rather than silently read without the fence.
fn verify_workspace_incarnation(
    adapter: &str,
    payload: &serde_json::Value,
    identities: &workspace_identity::SharedRootIdentities,
    incarnation: &str,
) -> Result<(), workspace_identity::RootIdentityRefusal> {
    use workspace_identity::RootIdentityRefusal::Unusable;
    if adapter != "code" && adapter != "workspace-extension" {
        return Err(Unusable(
            "workspace root identity is only carried by core Code reads",
        ));
    }
    if incarnation.len() > crate::machine_protocol::MAX_WORKSPACE_INCARNATION_BYTES {
        return Err(Unusable("workspace root identity is malformed"));
    }
    let Some(root) = payload.get("root").and_then(serde_json::Value::as_str) else {
        return Err(Unusable("Code request has no root"));
    };
    identities.lock().verify(root, incarnation)
}

fn validate_adapter_workspace(
    payload: &serde_json::Value,
    workspaces: &[MachineWorkspace],
    worktree_roots: &crate::session_workspace::WorktreeRoots,
) -> anyhow::Result<()> {
    for key in ["path", "worktree"] {
        let Some(value) = payload.get(key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            continue;
        }
        let canonical = path
            .canonicalize()
            .with_context(|| format!("canonicalizing {value}"))?;
        if !workspace_path_allowed(&canonical, workspaces, worktree_roots) {
            bail!("adapter path is outside the trusted Machine workspaces");
        }
    }
    Ok(())
}

async fn reconcile_components(
    request_id: String,
    desired: Vec<crate::machine_protocol::DesiredComponent>,
    store: Arc<ComponentStore>,
) -> Vec<MachineEvent> {
    let mut inventory = Vec::with_capacity(desired.len());
    for component in desired {
        match store.reconcile(component).await {
            Ok(component) => inventory.push(component),
            Err(error) => {
                return vec![MachineEvent::CommandResult {
                    busy: None,
                    request_id,
                    accepted: false,
                    detail: Some(format!("component reconciliation failed: {error:#}")),
                }];
            }
        }
    }
    vec![
        MachineEvent::Inventory {
            components: inventory,
            workspaces: None,
            workspace_identities: None,
            workspace_revision: None,
            workspace_owner: None,
            observed_at_ms: unix_ms(),
        },
        MachineEvent::CommandResult {
            busy: None,
            request_id,
            accepted: true,
            detail: None,
        },
    ]
}

fn login_challenge_tokens(line: &str) -> (Option<String>, Option<String>) {
    let mut verification_url = None;
    let mut user_code = None;
    let plain = strip_ansi_csi_sequences(line);
    for word in plain.split_whitespace() {
        let trimmed = word.trim_matches(|character: char| {
            matches!(character, '(' | ')' | '[' | ']' | ',' | ':' | ';')
        });
        if trimmed.starts_with("https://") {
            verification_url = Some(trimmed.to_owned());
            if let Some((_, query)) = trimmed.split_once("user_code=") {
                let code = query.split(['&', '#']).next().unwrap_or_default();
                if !code.is_empty() {
                    user_code = Some(code.to_owned());
                }
            }
        } else if trimmed.len() >= 6
            && trimmed.chars().all(|character| {
                character.is_ascii_uppercase() || character.is_ascii_digit() || character == '-'
            })
            && trimmed.contains('-')
        {
            user_code = Some(trimmed.to_owned());
        }
    }
    (verification_url, user_code)
}

fn strip_ansi_csi_sequences(value: &str) -> String {
    let mut plain = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\u{1b}' {
            plain.push(character);
            continue;
        }
        if characters.next() != Some('[') {
            continue;
        }
        for control in characters.by_ref() {
            if ('@'..='~').contains(&control) {
                break;
            }
        }
    }
    plain
}

fn authentication_process(
    command: &Path,
    arguments: &[String],
    environment: &BTreeMap<String, String>,
    terminal: &cowboy_provider_sdk::AuthTerminal,
    home: &Path,
) -> tokio::process::Command {
    let mut process = match terminal {
        cowboy_provider_sdk::AuthTerminal::Pipes => {
            let mut process = tokio::process::Command::new(command);
            process.args(arguments);
            process
        }
        cowboy_provider_sdk::AuthTerminal::Pty => {
            let command_line = std::iter::once(command.display().to_string())
                .chain(arguments.iter().cloned())
                .map(|value| shell_quote(&value))
                .collect::<Vec<_>>()
                .join(" ");
            let mut process = tokio::process::Command::new("script");
            process.args(["-q", "-e", "-f", "-c", &command_line, "/dev/null"]);
            process
        }
    };
    // Native login must not discover the daemon's credentials, profile
    // selectors, runtime injection flags, or project-local configuration.
    process.env_clear();
    for name in [
        "PATH",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NIX_SSL_CERT_FILE",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ] {
        if let Some(value) = std::env::var_os(name) {
            process.env(name, value);
        }
    }
    process
        .envs(environment)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("TMPDIR", home)
        .current_dir(home);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        process.as_std_mut().process_group(0);
    }
    process
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn apply_auth_preflight(
    home: &Path,
    steps: &[cowboy_provider_sdk::AuthPreflight],
) -> anyhow::Result<()> {
    for step in steps {
        match step {
            cowboy_provider_sdk::AuthPreflight::EnvFileKeyRequiredV1 { relative_path, key } => {
                let path = home.join(relative_path);
                let configured = std::env::var(key)
                    .ok()
                    .is_some_and(|value| !value.trim().is_empty())
                    || std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|contents| crate::plugin_auth_probe::dotenv_value(&contents, key))
                        .is_some_and(|value| !value.trim().is_empty());
                anyhow::ensure!(
                    configured,
                    "required authentication setting {key} is missing from {}",
                    path.display()
                );
            }
            cowboy_provider_sdk::AuthPreflight::JsonStringSetV1 {
                relative_path,
                path,
                value,
            } => {
                let destination = home.join(relative_path);
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut document = std::fs::read(&destination)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                    .unwrap_or_else(|| serde_json::json!({}));
                let mut cursor = &mut document;
                for segment in &path[..path.len().saturating_sub(1)] {
                    let object = cursor
                        .as_object_mut()
                        .context("authentication preflight JSON parent is not an object")?;
                    cursor = object
                        .entry(segment.clone())
                        .or_insert_with(|| serde_json::json!({}));
                }
                let leaf = path
                    .last()
                    .context("authentication preflight JSON path is empty")?;
                cursor
                    .as_object_mut()
                    .context("authentication preflight JSON target is not an object")?
                    .insert(leaf.clone(), serde_json::Value::String(value.clone()));
                let temporary = destination.with_extension("cowboy-login.partial");
                std::fs::write(&temporary, serde_json::to_vec_pretty(&document)?)?;
                #[cfg(unix)]
                std::fs::set_permissions(
                    &temporary,
                    std::os::unix::fs::PermissionsExt::from_mode(0o600),
                )?;
                std::fs::rename(temporary, destination)?;
            }
        }
    }
    Ok(())
}

// One task owns the complete temporary login executor and its cancellation,
// component, Provider, event, and isolated-home capabilities.
#[allow(clippy::too_many_arguments)]
async fn run_login(
    request_id: String,
    provider: String,
    auth_method: Option<String>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    components: Arc<ComponentStore>,
    providers: Arc<MachinePluginStore>,
    zed_adapter_socket: Option<PathBuf>,
    mut login: LoginIo,
) {
    let deadline = tokio::time::Instant::now() + login_process::TIMEOUT;
    let expires_at_ms = unix_ms().saturating_add(login_process::TIMEOUT.as_millis() as i64);
    if let Err(error) = login_process::check(&login.cancel, deadline) {
        command_login::refuse_portable_login(&login, &events, request_id, error.detail().into());
        return;
    }
    let Some(method_id) = auth_method.filter(|value| !value.trim().is_empty()) else {
        command_login::refuse_portable_login(
            &login,
            &events,
            request_id,
            "Provider authentication method is required".to_owned(),
        );
        return;
    };
    let (method, network, generation) = match providers.authentication_method(&provider, &method_id)
    {
        Ok(method) => method,
        Err(error) => {
            command_login::refuse_portable_login(&login, &events, request_id, format!("{error:#}"));
            return;
        }
    };
    if let cowboy_provider_sdk::AuthExecutor::SecretInputV1 {
        bundle_key: _,
        verification_url,
    } = &method.executor
    {
        run_secret_input_login(
            request_id,
            provider,
            method.id,
            method.label,
            verification_url.clone(),
            events,
            components,
            providers,
            zed_adapter_socket,
            login,
        )
        .await;
        return;
    }
    let cowboy_provider_sdk::AuthExecutor::CommandV1 {
        component,
        arguments,
        terminal,
        challenge,
        mut environment,
        preflight,
    } = method.executor
    else {
        unreachable!("secret executor returned above")
    };
    let home = match providers.prepare_auth_candidate_home(&provider, &request_id) {
        Ok(home) => home,
        Err(error) => {
            command_login::refuse_portable_login(
                &login,
                &events,
                request_id,
                format!("preparing isolated authentication home failed: {error:#}"),
            );
            return;
        }
    };
    let mut candidate_cleanup = crate::machine_plugins::AuthCandidateCleanup::new(
        Arc::clone(&providers),
        &provider,
        &request_id,
    );
    if let Err(error) = apply_auth_preflight(&home, &preflight) {
        command_login::refuse_portable_login(
            &login,
            &events,
            request_id,
            format!("preparing Provider authentication failed: {error:#}"),
        );
        return;
    }
    let command =
        match providers.authentication_component_command(&provider, &component, &generation) {
            Ok(command) => command,
            Err(error) => {
                command_login::refuse_portable_login(
                    &login,
                    &events,
                    request_id,
                    format!("{error:#}"),
                );
                return;
            }
        };
    // Only configuration explicitly requested by the signed login contract may
    // cross the environment boundary (for example a Cloud project selection).
    for step in &preflight {
        if let cowboy_provider_sdk::AuthPreflight::EnvFileKeyRequiredV1 { key, .. } = step
            && let Ok(value) = std::env::var(key)
        {
            environment.entry(key.clone()).or_insert(value);
        }
    }
    let process = network_policy::authentication_process_with_network(
        &command,
        &arguments,
        &environment,
        &terminal,
        &home,
        network,
    );
    let (child, containment, unit_guard) = match command_login::spawn_portable_login_process(
        process,
        network.is_some(),
        &providers,
        &login,
        &request_id,
        deadline,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            command_login::refuse_portable_login(&login, &events, request_id, error);
            return;
        }
    };
    let contained = containment.is_some();
    candidate_cleanup.process_started();
    let _ = events.send(MachineEvent::LoginState {
        busy: None,
        request_id: request_id.clone(),
        provider: provider.clone(),
        state: AuthState::Pending,
        account_label: None,
        detail: Some("starting browser authorization".to_owned()),
    });
    let mut verification_url = None;
    let mut user_code = None;
    let mut challenge_sent = false;
    let mut status = login_process::run_optional_containment(
        child,
        &mut login.cancel,
        &mut login.input,
        deadline,
        |line| {
            let (line_url, line_code) = login_challenge_tokens(&line);
            if line_url.is_some() {
                verification_url = line_url;
            }
            if line_code.is_some() {
                user_code = line_code;
            }
            let browser_device_flow = challenge == cowboy_provider_sdk::AuthChallenge::DeviceCode;
            let challenge_ready = !browser_device_flow || user_code.is_some();
            if !challenge_sent
                && challenge_ready
                && let Some(url) = verification_url.clone()
            {
                let _ = events.send(MachineEvent::LoginChallenge {
                    request_id: request_id.clone(),
                    provider: provider.clone(),
                    verification_url: url,
                    user_code: user_code.clone(),
                    input_required: !browser_device_flow,
                    input_label: None,
                    secret_input: false,
                    expires_at_ms,
                });
                challenge_sent = true;
            }
        },
        containment,
    )
    .await;
    command_login::finish_portable_login_process(
        &mut status,
        unit_guard,
        &providers,
        contained,
        (&provider, &request_id),
        &mut candidate_cleanup,
    )
    .await;
    let (status, candidate, service_ready) = {
        let mut sessions = login.sessions.lock();
        let status = login_process::reconcile(
            status,
            sessions.contains_key(&request_id),
            &login.cancel,
            deadline,
        );
        let signed_in = status.as_ref().is_ok_and(|status| status.success());
        let candidate = signed_in
            .then(|| {
                providers.mark_auth_candidate_completed(&provider, &request_id)?;
                providers.export_auth_candidate(&provider, &method_id, &request_id)
            })
            .transpose();
        let mut service_ready = false;
        if let Ok(Some(candidate)) = candidate.as_ref() {
            service_ready = events
                .send(MachineEvent::ServiceAuthCandidate {
                    request_id: request_id.clone(),
                    provider_id: provider.clone(),
                    account_id: providers.account_id().clone(),
                    native_identity: candidate.native_identity.clone(),
                    auth_method: method_id.clone(),
                    provider_version: candidate.provider_version.clone(),
                    generation_digest: candidate.generation_digest.clone(),
                    auth_contract_fingerprint: candidate.auth_contract_fingerprint.clone(),
                    portable_schema: candidate.bundle.portable_schema.clone(),
                    bundle: candidate.bundle.values.clone(),
                    account_label: None,
                })
                .is_ok();
            if service_ready && let Some(session) = sessions.get_mut(&request_id) {
                session.candidate = Some(candidate_cleanup.transfer());
            }
        }
        if !service_ready {
            sessions.remove(&request_id);
        }
        (status, candidate, service_ready)
    };
    let signed_in = status.as_ref().is_ok_and(|status| status.success());
    let cleanup_error = if service_ready {
        None
    } else {
        candidate_cleanup.discard().err()
    };
    let _ = events.send(MachineEvent::LoginState { busy: None,
        request_id: request_id.clone(),
        provider: provider.clone(),
        state: if service_ready {
            AuthState::Pending
        } else if cleanup_error.is_none() && matches!(status, Err(login_process::Failure::Cancelled)) {
            AuthState::SignedOut
        } else {
            AuthState::Error
        },
        account_label: None,
        detail: if service_ready {
            Some("login completed; promoting credentials to Matrix Service".to_owned())
        } else if let Some(error) = cleanup_error {
            Some(format!("temporary credential cleanup failed: {error:#}"))
        } else if !signed_in {
            Some(status.err().map_or("provider login did not complete", |error| error.detail()).to_owned())
        } else {
            candidate.err().map_or_else(|| Some("credential candidate could not be queued for Service promotion".into()), |error| Some(format!(
                "login completed but credentials could not be promoted to Matrix Service scope: {error:#}"
            )))
        },
    });
    if service_ready {
        let inventory = collect_inventory(&components, zed_adapter_socket.as_deref()).await;
        let _ = events.send(MachineEvent::Inventory {
            components: inventory,
            workspaces: None,
            workspace_identities: None,
            workspace_revision: None,
            workspace_owner: None,
            observed_at_ms: unix_ms(),
        });
    }
}

// Secret input follows the same single-task ownership boundary as command
// login, with method presentation fields carried explicitly.
#[allow(clippy::too_many_arguments)]
async fn run_secret_input_login(
    request_id: String,
    provider: String,
    method_id: String,
    method_label: String,
    verification_url: String,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    components: Arc<ComponentStore>,
    providers: Arc<MachinePluginStore>,
    zed_adapter_socket: Option<PathBuf>,
    mut login: LoginIo,
) {
    let deadline = tokio::time::Instant::now() + login_process::TIMEOUT;
    let expires_at_ms = unix_ms().saturating_add(login_process::TIMEOUT.as_millis() as i64);
    let _ = events.send(MachineEvent::LoginState {
        busy: None,
        request_id: request_id.clone(),
        provider: provider.clone(),
        state: AuthState::Pending,
        account_label: None,
        detail: Some(format!("waiting for {method_label}")),
    });
    let _ = events.send(MachineEvent::LoginChallenge {
        request_id: request_id.clone(),
        provider: provider.clone(),
        verification_url,
        user_code: None,
        input_required: true,
        input_label: Some(method_label),
        secret_input: true,
        expires_at_ms,
    });
    let mut candidate = providers
        .with_secret_input(&provider, &request_id, || async {
            match login_process::input(&mut login.cancel, &mut login.input, deadline).await {
                Ok(secret) => providers.auth_candidate_from_secret(&provider, &method_id, &secret),
                Err(error) => Err(anyhow::anyhow!(error.detail())),
            }
        })
        .await;
    // Cancellation and candidate publication share the registry lock. Input
    // readiness alone is not admission: teardown may have won since the await.
    let publication = {
        let mut sessions = login.sessions.lock();
        let result = login_process::publish(
            sessions.contains_key(&request_id),
            &login.cancel,
            deadline,
            || {
                if let Ok(candidate) = candidate.as_ref() {
                    events
                        .send(MachineEvent::ServiceAuthCandidate {
                            request_id: request_id.clone(),
                            provider_id: provider.clone(),
                            account_id: providers.account_id().clone(),
                            native_identity: candidate.native_identity.clone(),
                            auth_method: method_id,
                            provider_version: candidate.provider_version.clone(),
                            generation_digest: candidate.generation_digest.clone(),
                            auth_contract_fingerprint: candidate.auth_contract_fingerprint.clone(),
                            portable_schema: candidate.bundle.portable_schema.clone(),
                            bundle: candidate.bundle.values.clone(),
                            account_label: None,
                        })
                        .map_err(|_| ())?;
                }
                Ok(())
            },
        );
        sessions.remove(&request_id);
        result
    };
    if let Err(error) = publication {
        candidate = Err(anyhow::anyhow!(error.detail()));
    }
    let service_ready = candidate.is_ok();
    let _ = events.send(MachineEvent::LoginState {
        busy: None,
        request_id: request_id.clone(),
        provider,
        state: if service_ready {
            AuthState::Pending
        } else {
            AuthState::Error
        },
        account_label: None,
        detail: if service_ready {
            Some("credential accepted; promoting it to Matrix Service".to_owned())
        } else {
            candidate.err().map(|error| error.to_string())
        },
    });
    if service_ready {
        let inventory = collect_inventory(&components, zed_adapter_socket.as_deref()).await;
        let _ = events.send(MachineEvent::Inventory {
            components: inventory,
            workspaces: None,
            workspace_identities: None,
            workspace_revision: None,
            workspace_owner: None,
            observed_at_ms: unix_ms(),
        });
    }
}

fn current_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::Macos
    } else {
        Platform::Linux
    }
}

fn load_workspace_snapshot(path: &Path, fallback: &[String]) -> anyhow::Result<WorkspaceSnapshot> {
    let file = match std::fs::read(path) {
        Ok(contents) => Some(
            serde_json::from_slice::<WorkspaceFile>(&contents)
                .with_context(|| format!("parsing workspace configuration {}", path.display()))?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error)
                .with_context(|| format!("reading workspace configuration {}", path.display()));
        }
    };
    let (revision, values, display_names) = if let Some(file) = file {
        if file.version != 1 {
            bail!(
                "workspace configuration {} uses unsupported version {}",
                path.display(),
                file.version
            );
        }
        if file.revision.trim().is_empty() {
            bail!(
                "workspace configuration {} has an empty revision",
                path.display()
            );
        }
        (Some(file.revision), file.workspaces, file.display_names)
    } else {
        (None, fallback.to_vec(), std::collections::BTreeMap::new())
    };
    let mut workspaces = parse_workspaces(&values)?;
    for (id, name) in display_names {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            bail!("workspace display name for {id:?} is invalid");
        }
        let workspace = workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
            .with_context(|| format!("display name refers to unknown workspace {id:?}"))?;
        workspace.display_name = name;
    }
    Ok(WorkspaceSnapshot {
        owner: crate::machine_protocol::projects::Owner::Host,
        revision,
        workspaces,
    })
}

fn parse_workspaces(values: &[String]) -> anyhow::Result<Vec<MachineWorkspace>> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let (id, path) = value
            .split_once('=')
            .with_context(|| format!("workspace {value:?} must use id=/absolute/path"))?;
        if id.trim().is_empty() || id.contains('/') {
            bail!("workspace id {id:?} is invalid");
        }
        let (canonical, available) =
            crate::workspace_roots::resolve_configured_root(Path::new(path))
                .with_context(|| format!("canonicalizing workspace {id:?} at {path:?}"))?;
        if available && !canonical.is_dir() {
            bail!("workspace {id:?} is not a directory");
        }
        if !available {
            tracing::warn!(
                workspace_id = id,
                workspace_path = %canonical.display(),
                "configured workspace is pending synchronization on this Machine"
            );
        }
        out.push(MachineWorkspace {
            id: id.to_owned(),
            display_name: id.to_owned(),
            canonical_path: canonical.display().to_string(),
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

fn reject_untrusted_workspace(
    frame: &crate::runtime_wire::Frame,
    workspaces: &[MachineWorkspace],
    worktree_roots: &crate::session_workspace::WorktreeRoots,
    execution: Option<&execution::Manager>,
) -> Option<crate::runtime_wire::Frame> {
    let crate::runtime_wire::Frame::CoreCommand {
        command: crate::runtime_wire::CoreCommand::EnsureSession { session },
    } = frame
    else {
        return None;
    };
    let allowed = if session.execution_binding.is_some() {
        execution.is_some_and(|manager| manager.owns_runtime_entry(session, workspaces))
    } else {
        std::fs::canonicalize(&session.cwd)
            .ok()
            .is_some_and(|target| workspace_path_allowed(&target, workspaces, worktree_roots))
    };
    (!allowed).then(|| crate::runtime_wire::Frame::CommandAck {
        busy: None,
        session_id: session.session_id.clone(),
        command_id: format!("ensure:{}", session.session_id),
        accepted: false,
        reason: Some(format!(
            "session workspace is outside this Machine's trusted roots: {}",
            session.cwd
        )),
    })
}

fn workspace_path_allowed(
    target: &Path,
    workspaces: &[MachineWorkspace],
    worktree_roots: &crate::session_workspace::WorktreeRoots,
) -> bool {
    workspaces.iter().any(|workspace| {
        crate::workspace_roots::canonical_target_within_root(
            target,
            Path::new(&workspace.canonical_path),
        )
    }) || worktree_roots.all().any(|root| {
        root.canonicalize()
            .is_ok_and(|root| target.starts_with(root))
    })
}

/// Session worktree roots for this Machine: the configured root, with the
/// `<state-dir>/worktrees` default kept for sessions created before a move.
fn machine_worktree_roots(
    configured: Option<PathBuf>,
    state_dir: &Path,
) -> crate::session_workspace::WorktreeRoots {
    let default = state_dir.join("worktrees");
    match configured {
        Some(root) => crate::session_workspace::WorktreeRoots::moved(root, default),
        None => crate::session_workspace::WorktreeRoots::single(default),
    }
}

/// Operator-declared execution variables must be distinct, outside the base
/// set and reserved namespaces, and fit the target environment bound.
fn validate_execution_env(names: Vec<String>) -> anyhow::Result<Vec<String>> {
    let mut seen = std::collections::BTreeSet::new();
    for name in &names {
        anyhow::ensure!(
            crate::execution_target_environment::operator_name_allowed(name),
            "execution environment variable {name:?} is reserved or invalid"
        );
        anyhow::ensure!(
            seen.insert(name),
            "execution environment variable {name:?} repeats"
        );
    }
    anyhow::ensure!(
        crate::execution_target_environment::BASE.len() + names.len()
            <= crate::execution_target_environment::MAX,
        "too many execution environment variables"
    );
    Ok(names)
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_millis().try_into().unwrap_or(i64::MAX))
}

fn queue_controller_message(
    tx: &tokio::sync::mpsc::UnboundedSender<Message>,
    message: Message,
) -> anyhow::Result<()> {
    tx.send(message)
        .map_err(|_| anyhow::anyhow!("Machine controller writer queue closed"))
}

fn queue_controller_frame(
    tx: &tokio::sync::mpsc::UnboundedSender<Message>,
    frame: &MachineFrame,
) -> anyhow::Result<()> {
    let text = serde_json::to_string(frame).context("serializing Machine frame")?;
    queue_controller_message(tx, Message::Text(text.into()))
}

async fn write_controller_messages<S>(
    socket: S,
    messages: tokio::sync::mpsc::UnboundedReceiver<Message>,
    features: impl Into<crate::machine_transport::Features>,
    credit: Option<Arc<crate::machine_transport::Credit>>,
) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    crate::machine_transport::write(socket, messages, features, credit).await
}

#[cfg(test)]
async fn write_runtime_frames<W>(
    mut writer: W,
    mut frames: tokio::sync::mpsc::UnboundedReceiver<crate::runtime_wire::Frame>,
) -> anyhow::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    write_runtime_frames_with_timeout(&mut writer, &mut frames, MACHINE_FRAME_SEND_TIMEOUT).await
}

#[cfg(test)]
async fn write_runtime_frames_with_timeout<W>(
    writer: &mut W,
    frames: &mut tokio::sync::mpsc::UnboundedReceiver<crate::runtime_wire::Frame>,
    timeout: Duration,
) -> anyhow::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    wrap_up_hint::write_runtime_frames_with_hints(writer, frames, None, timeout).await
}

async fn send_frame<S>(socket: &mut S, frame: &MachineFrame) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    send_frame_with_timeout(socket, frame, MACHINE_FRAME_SEND_TIMEOUT).await
}

async fn send_frame_with_timeout<S>(
    socket: &mut S,
    frame: &MachineFrame,
    timeout: Duration,
) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let text = serde_json::to_string(frame).context("serializing Machine frame")?;
    tokio::time::timeout(timeout, socket.send(Message::Text(text.into())))
        .await
        .context("Machine frame send timed out")??;
    Ok(())
}

async fn receive_frame<S>(socket: &mut S) -> anyhow::Result<MachineFrame>
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(&text).context("parsing Machine frame");
            }
            Some(Ok(Message::Close(_))) | None => bail!("Machine WebSocket closed"),
            Some(Err(error)) => return Err(error).context("reading Machine WebSocket"),
            Some(Ok(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn login_account_selection_never_falls_back_to_default() {
        let root = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                root.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let protocol = crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION;
        assert!(super::login_account_store(&store, &account, protocol - 1).is_err());
        assert!(!root.path().join("provider-auth/accounts").exists());
        let scoped = super::login_account_store(&store, &account, protocol).unwrap();
        assert_eq!(scoped.account_id(), &account);
        assert!(super::login_account_store(&scoped, &Default::default(), protocol).is_err());
        let other = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert!(super::login_account_store(&scoped, &other, protocol).is_err());
        assert!(store.account_id().is_default());
    }

    /// Logins are independent of the Machine browser: a login that starts,
    /// publishes its challenge (verification URL included) and ends never
    /// reaches a running browser instance, nor emits any browser event on
    /// the connection both share.
    #[tokio::test]
    async fn a_login_lifecycle_never_touches_a_browser_instance() {
        use crate::machine_protocol::MachineEvent;
        let mut browser = crate::machine_browser::manager::tests::RunningBrowser::start().await;
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let _uplink = browser.attach(events.clone());
        // Attaching announces the running instance once; nothing after.
        while received.try_recv().is_ok() {}

        let state = tempfile::tempdir().unwrap();
        let components = std::sync::Arc::new(
            super::ComponentStore::new(state.path().join("components"), None, "fixture".into())
                .unwrap(),
        );
        let providers = std::sync::Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                &state.path().join("plugins"),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let sessions: super::LoginSessions = std::sync::Arc::default();
        let (cancel_tx, cancel) = tokio::sync::watch::channel(false);
        let (input_tx, input) = tokio::sync::mpsc::channel(1);
        sessions.lock().insert(
            "login-1".into(),
            super::LoginSession::new(cancel_tx, input_tx),
        );
        let login = tokio::spawn(super::run_secret_input_login(
            "login-1".into(),
            "grok".into(),
            "api-key".into(),
            "API key".into(),
            "https://console.x.ai/".into(),
            events,
            components,
            providers,
            None,
            super::LoginIo {
                cancel,
                input,
                sessions: std::sync::Arc::clone(&sessions),
            },
        ));
        let mut challenged = false;
        while !challenged {
            let event = tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
                .await
                .expect("the login published no challenge")
                .unwrap();
            assert!(
                !matches!(event, MachineEvent::Browser { .. }),
                "a login emitted a browser event: {event:?}"
            );
            challenged = matches!(event, MachineEvent::LoginChallenge { .. });
        }
        browser.assert_untouched().await;
        assert!(super::request_login_cancel(&sessions, "login-1"));
        tokio::time::timeout(std::time::Duration::from_secs(5), login)
            .await
            .expect("the cancelled login did not end")
            .unwrap();
        assert!(!sessions.lock().contains_key("login-1"));
        while let Ok(event) = received.try_recv() {
            assert!(
                !matches!(event, MachineEvent::Browser { .. }),
                "a login emitted a browser event: {event:?}"
            );
        }
        browser.assert_untouched().await;
    }
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn native_login_cannot_inherit_host_credentials_or_configuration() {
        const CHILD: &str = "COWBOY_LOGIN_ENV_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Seed a separate test process: mutating this process's environment
            // would race the rest of the test suite and needs unsafe Rust.
            let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "machine_cli::tests::native_login_cannot_inherit_host_credentials_or_configuration", "--nocapture"])
                .env(CHILD, "1").env("HTTP_PROXY", "http://127.0.0.1:1");
            for name in [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CONFIG_DIR",
                "OPENAI_API_KEY",
                "CODEX_HOME",
                "DEEPSEEK_API_KEY",
                "XAI_API_KEY",
                "NODE_OPTIONS",
                "BASH_ENV",
            ] {
                child.env(name, "synthetic-parent-value");
            }
            let output = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                child.kill_on_drop(true).output(),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let script = r#"
            test "$HOME" = "$PWD" &&
            test "$XDG_CONFIG_HOME" = "$HOME/.config" &&
            test "$XDG_DATA_HOME" = "$HOME/.local/share" &&
            test "$XDG_CACHE_HOME" = "$HOME/.cache" &&
            test "$XDG_STATE_HOME" = "$HOME/.local/state" &&
            test "$TMPDIR" = "$HOME" &&
            test "$HTTP_PROXY" = "http://127.0.0.1:1" &&
            test "$FIXTURE_SETTING" = "declared" &&
            test -z "$ANTHROPIC_API_KEY$ANTHROPIC_AUTH_TOKEN$CLAUDE_CODE_OAUTH_TOKEN$CLAUDE_CONFIG_DIR$OPENAI_API_KEY$CODEX_HOME$DEEPSEEK_API_KEY$XAI_API_KEY$NODE_OPTIONS$BASH_ENV$COWBOY_LOGIN_ENV_TEST_CHILD"
        "#;
        let declared = BTreeMap::from([
            ("FIXTURE_SETTING".into(), "declared".into()),
            ("HOME".into(), "/must-not-use".into()),
        ]);
        let output = super::authentication_process(
            std::path::Path::new("sh"),
            &["-c".into(), script.into()],
            &declared,
            &cowboy_provider_sdk::AuthTerminal::Pipes,
            home.path(),
        )
        .output()
        .await
        .unwrap();
        assert!(
            output.status.success(),
            "isolated login environment check failed"
        );
    }

    #[test]
    fn durable_state_requests_are_empty_and_wait_for_a_broker() {
        let view = crate::machine_broker::DurableStateView::default();
        let empty = serde_json::json!({});
        // No broker has attached yet (startup), so there is nothing to report.
        let error = super::durable_state_reply(&empty, &view).unwrap_err();
        assert!(format!("{error:#}").contains("not available yet"));
        // A request that carries anything at all is refused before any read.
        for payload in [
            serde_json::json!({"sessionId": "sess-1"}),
            serde_json::json!(null),
            serde_json::json!([]),
            serde_json::json!("durable-state"),
        ] {
            let error = super::durable_state_reply(&payload, &view).unwrap_err();
            assert!(format!("{error:#}").contains("invalid durable state request"));
        }
    }
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use clap::Parser as _;

    use super::{
        Args, WorkspaceConfig, bootstrap_acp_inventory, code_adapter_trusted_roots,
        disabled_provider_slots_from, load_enrolled_machine_id, load_workspace_snapshot,
        login_challenge_tokens, machine_worktree_roots, managed_provider_environment,
        npm_package_for_component, npm_script_shell_with, npm_update_is_confirmed_by_inventory,
        parse_workspaces, persist_enrolled_machine_id, pin_cli_runtime_args,
        provider_auth_roll_target, provider_for_component, queue_controller_frame,
        reject_untrusted_workspace, resolve_runtime_machine_id, select_code_adapter_executable,
        selected_zed_pair, send_frame_with_timeout, validate_controller_url,
        validate_execution_env, workspace_path_allowed, write_controller_messages,
        write_runtime_frames, write_runtime_frames_with_timeout,
    };
    use crate::machine_components::ComponentStore;
    use crate::machine_plugins::PluginInventoryReceipt;
    use crate::machine_protocol::{
        ArtifactFormat, ComponentId, ComponentInventory, ComponentKind, ComponentState,
        ComponentUpdate, DesiredComponent, MachineFrame, ProviderAuthAction,
        ProviderMaterializationState, ProviderReplicaState,
    };

    use crate::runtime_wire::{CoreCommand, Frame, StartSession};

    #[tokio::test]
    async fn refused_welcome_host_reconcile_does_not_request_restart() {
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(state.path().join("session-deletions")).unwrap();
        std::fs::write(state.path().join("session-deletions/deletions.json"), "{}").unwrap();
        let store = std::sync::Arc::new(
            ComponentStore::new(state.path().join("components"), None, "fixture".into()).unwrap(),
        );
        let desired = serde_json::from_value(serde_json::json!({
            "id": {"kind": "machine_host", "slot": ""},
            "version": "fixture", "generation": "fixture",
            "artifact_url": "http://127.0.0.1:1/never-fetched",
            "digest": "fixture", "artifact_format": "raw", "automatic": false
        }))
        .unwrap();
        let events = super::reconcile_components("welcome".into(), vec![desired], store).await;
        assert!(
            matches!(&events[..], [crate::machine_protocol::MachineEvent::CommandResult {
            accepted: false, detail: Some(detail), ..
        }] if detail.contains("portable Session deletion reader admission"))
        );
        assert!(!super::accepted_component_restart(true, &events));
    }

    fn detected_cli_args(plugin_id: &str) -> String {
        crate::plugin_runtime_args::path_detect()
            .into_iter()
            .find(|detect| detect.plugin_id == plugin_id)
            .and_then(|detect| detect.args)
            .unwrap_or_else(|| panic!("missing PATH arguments for {plugin_id}"))
    }

    #[test]
    fn a_new_applied_auth_generation_rolls_the_same_provider() {
        let mut receipt = PluginInventoryReceipt {
            provider_id: "codex".to_owned(),
            auth_generation: 2,
            auth_generation_advanced: true,
            runtime_changed: true,
            replica_state: ProviderReplicaState::Current,
            materialization_state: ProviderMaterializationState::Current,
        };
        assert_eq!(
            provider_auth_roll_target(&receipt, ProviderAuthAction::Apply).as_deref(),
            Some("codex")
        );
        receipt.auth_generation_advanced = false;
        assert_eq!(
            provider_auth_roll_target(&receipt, ProviderAuthAction::Apply),
            None
        );
        receipt.auth_generation_advanced = true;
        assert_eq!(
            provider_auth_roll_target(&receipt, ProviderAuthAction::Wipe).as_deref(),
            Some("codex")
        );
        // A replayed wipe (no new generation) rolls nothing again.
        receipt.auth_generation_advanced = false;
        assert_eq!(
            provider_auth_roll_target(&receipt, ProviderAuthAction::Wipe),
            None
        );
        receipt.auth_generation_advanced = true;
        // A refresh this Machine produced: nothing its workers read changed.
        receipt.runtime_changed = false;
        assert_eq!(
            provider_auth_roll_target(&receipt, ProviderAuthAction::Apply),
            None
        );
    }

    #[test]
    fn remote_controller_requires_https() {
        assert!(validate_controller_url("https://cowboy.example").is_ok());
        assert!(validate_controller_url("http://cowboy.example").is_err());
    }

    #[test]
    fn enrolled_machine_id_wins_over_cli_default() {
        let dir = std::env::temp_dir().join(format!(
            "cowboy-enrolled-id-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("tempdir");
        assert_eq!(
            resolve_runtime_machine_id("local", &dir, Some("m-aabbccddeeff0011")),
            "m-aabbccddeeff0011"
        );
        persist_enrolled_machine_id(&dir, "m-aabbccddeeff0011").expect("persist");
        assert_eq!(
            load_enrolled_machine_id(&dir).as_deref(),
            Some("m-aabbccddeeff0011")
        );
        assert_eq!(
            resolve_runtime_machine_id("local", &dir, None),
            "m-aabbccddeeff0011"
        );
        assert_eq!(
            resolve_runtime_machine_id("local", &dir.join("missing"), None),
            "local"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loopback_controller_allows_plaintext_for_hermetic_tests() {
        assert!(validate_controller_url("http://127.0.0.1:43333").is_ok());
        assert!(validate_controller_url("http://localhost:43333").is_ok());
    }

    #[test]
    fn provider_usage_status_does_not_require_a_controller() {
        let args = Args::try_parse_from([
            "cowboy-machine",
            "--provider-usage-status",
            "--state-dir",
            "/tmp/cowboy-machine-status-test",
        ])
        .expect("parse read-only status command");
        assert!(args.provider_usage_status);
    }

    #[test]
    fn artifact_cache_import_is_separate_from_daemon_and_diagnostic_modes() {
        let digest = format!("sha256:{}", "0".repeat(64));
        let base = [
            "cowboy-machine",
            "--cache-runtime-artifact",
            "/tmp/public-runtime",
            "--artifact-sha256",
            &digest,
            "--state-dir",
            "/tmp/service-state",
        ];
        assert!(Args::try_parse_from(base).unwrap().controller_url.is_none());
        for other in [
            vec!["--provider-usage-status"],
            vec!["--check-telemetry-writer-policy"],
            vec!["--controller-url", "https://example.test"],
        ] {
            assert!(Args::try_parse_from(base.into_iter().chain(other)).is_err());
        }
        assert!(
            Args::try_parse_from([
                "cowboy-machine",
                "--cache-runtime-artifact",
                "/tmp/public-runtime"
            ])
            .is_err()
        );
    }

    #[tokio::test]
    async fn stalled_controller_write_times_out_instead_of_fencing_all_workers() {
        let sink = futures::sink::unfold((), |(), _message| async move {
            std::future::pending::<Result<(), std::io::Error>>().await
        });
        futures::pin_mut!(sink);
        let error = send_frame_with_timeout(
            &mut sink,
            &MachineFrame::Heartbeat { sent_at_ms: 1 },
            Duration::from_millis(10),
        )
        .await
        .expect_err("stalled write must fail closed");
        assert!(error.to_string().contains("Machine frame send timed out"));
    }

    #[tokio::test]
    async fn controller_outbound_burst_does_not_disconnect_while_writer_is_backpressured() {
        let sink = futures::sink::unfold((), |(), _message| async move {
            std::future::pending::<Result<(), std::io::Error>>().await
        });
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let writer = tokio::spawn(write_controller_messages(Box::pin(sink), rx, false, None));

        queue_controller_frame(&tx, &MachineFrame::Heartbeat { sent_at_ms: 0 })
            .expect("queue frame that stalls in the WebSocket sink");
        tokio::task::yield_now().await;
        for sent_at_ms in 1..=128 {
            queue_controller_frame(&tx, &MachineFrame::Heartbeat { sent_at_ms })
                .expect("buffer burst beyond the retired 64-frame limit");
        }

        assert!(
            !writer.is_finished(),
            "backpressure must not close the writer"
        );
        writer.abort();
        assert!(
            writer
                .await
                .expect_err("aborted writer must stop")
                .is_cancelled(),
            "writer task should only stop because the test cancelled it"
        );
    }

    #[tokio::test]
    async fn stalled_runtime_write_times_out_without_blocking_controller_heartbeat() {
        let (mut writer, _reader) = tokio::io::duplex(1);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(crate::runtime_wire::Frame::Heartbeat)
            .expect("queue runtime heartbeat");
        drop(tx);

        let error =
            write_runtime_frames_with_timeout(&mut writer, &mut rx, Duration::from_millis(10))
                .await
                .expect_err("stalled runtime write must fail closed");
        assert!(
            error
                .to_string()
                .contains("Machine runtime frame write timed out")
        );
    }

    #[tokio::test]
    async fn controller_runtime_burst_does_not_disconnect_while_writer_is_backpressured() {
        let (writer, _reader) = tokio::io::duplex(1);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let writer = tokio::spawn(write_runtime_frames(writer, rx));

        tx.send(crate::runtime_wire::Frame::Heartbeat)
            .expect("queue frame that stalls in the local broker socket");
        tokio::task::yield_now().await;
        for _ in 0..128 {
            tx.send(crate::runtime_wire::Frame::Heartbeat)
                .expect("buffer burst beyond the retired 64-frame limit");
        }

        assert!(
            !writer.is_finished(),
            "broker backpressure must not close the runtime writer"
        );
        writer.abort();
        assert!(
            writer
                .await
                .expect_err("aborted writer must stop")
                .is_cancelled(),
            "writer task should only stop because the test cancelled it"
        );
    }

    #[test]
    fn grok_device_login_url_exposes_the_official_browser_code() {
        let (url, code) =
            login_challenge_tokens("https://accounts.x.ai/oauth2/device?user_code=XDR4-AT53");
        assert_eq!(
            url.as_deref(),
            Some("https://accounts.x.ai/oauth2/device?user_code=XDR4-AT53")
        );
        assert_eq!(code.as_deref(), Some("XDR4-AT53"));

        let (url, code) = login_challenge_tokens("Confirm this code: XDR4-AT53");
        assert_eq!(url, None);
        assert_eq!(code.as_deref(), Some("XDR4-AT53"));
    }

    #[test]
    fn codex_device_login_ignores_terminal_color_sequences() {
        let (url, code) =
            login_challenge_tokens("\u{1b}[94mhttps://auth.openai.com/codex/device\u{1b}[0m");
        assert_eq!(url.as_deref(), Some("https://auth.openai.com/codex/device"));
        assert_eq!(code, None);

        let (url, code) = login_challenge_tokens("\u{1b}[94mV3RI-TZLH9\u{1b}[0m");
        assert_eq!(url, None);
        assert_eq!(code.as_deref(), Some("V3RI-TZLH9"));

        let (url, code) = login_challenge_tokens("Authenticate command-line tools");
        assert_eq!(url, None);
        assert_eq!(code, None);
    }

    #[test]
    fn disabled_provider_aliases_are_normalized() {
        // A retired Provider identity (Gemini) remains an exact pass-through, so
        // an older configuration that still disables it stays valid.
        assert_eq!(
            disabled_provider_slots_from("claude-code, claude-deepseek, gemini, codex-deepseek"),
            ["claude", "claude-deepseek", "gemini", "codex-deepseek"]
        );
    }

    #[test]
    fn grok_runtime_args_override_a_stale_bootstrap_environment() {
        let mut environment = BTreeMap::from([(
            "COWBOY_ACP_GROK_ARGS".to_owned(),
            "--no-auto-update --always-approve agent --no-leader stdio".to_owned(),
        )]);
        pin_cli_runtime_args(&mut environment, &[]);
        assert_eq!(
            environment["COWBOY_ACP_GROK_ARGS"],
            detected_cli_args("grok")
        );

        // Disabling another Provider leaves Grok's pinned arguments in place.
        pin_cli_runtime_args(&mut environment, &["codex".to_owned()]);
        assert_eq!(
            environment["COWBOY_ACP_GROK_ARGS"],
            detected_cli_args("grok")
        );

        pin_cli_runtime_args(&mut environment, &["grok".to_owned()]);
        assert!(!environment.contains_key("COWBOY_ACP_GROK_ARGS"));
    }

    #[test]
    fn either_claude_lane_keeps_the_shared_runtime_enabled() {
        assert!(crate::plugin_runtime_args::adapter_runtime_enabled(
            "claude",
            &["claude".to_owned()]
        ));
        assert!(crate::plugin_runtime_args::adapter_runtime_enabled(
            "claude",
            &["claude-deepseek".to_owned()]
        ));
        assert!(!crate::plugin_runtime_args::adapter_runtime_enabled(
            "claude",
            &["claude".to_owned(), "claude-deepseek".to_owned(),]
        ));
    }

    #[test]
    fn bootstrap_inventory_reports_effective_worker_generation() {
        let inventory = bootstrap_acp_inventory("worker-content-address");
        assert_eq!(inventory.id.kind, ComponentKind::AcpRuntime);
        assert_eq!(inventory.generation, "worker-content-address");
        assert_eq!(inventory.detail.as_deref(), Some("bootstrap generation"));
    }

    #[test]
    fn npm_updates_are_confined_to_known_component_ids() {
        assert_eq!(
            npm_package_for_component(&ComponentId {
                kind: ComponentKind::ProviderAdapter,
                slot: "codex".to_owned(),
            }),
            Some("@agentclientprotocol/codex-acp")
        );
        assert_eq!(
            npm_package_for_component(&ComponentId {
                kind: ComponentKind::ProviderAdapter,
                slot: "arbitrary-package".to_owned(),
            }),
            None
        );
        assert_eq!(
            provider_for_component(&ComponentId {
                kind: ComponentKind::ProviderCli,
                slot: "claude".to_owned(),
            }),
            Some("claude-code")
        );
        assert_eq!(
            npm_package_for_component(&ComponentId {
                kind: ComponentKind::ProviderCli,
                slot: "grok".to_owned(),
            }),
            Some("@xai-official/grok")
        );
        assert_eq!(
            provider_for_component(&ComponentId {
                kind: ComponentKind::ProviderCli,
                slot: "grok".to_owned(),
            }),
            Some("grok")
        );
    }

    #[test]
    fn npm_lifecycle_shell_falls_back_to_the_nixos_system_profile() {
        let shell = npm_script_shell_with(
            Some(std::ffi::OsStr::new("/service/node/bin:/service/git/bin")),
            |candidate| candidate == std::path::Path::new("/run/current-system/sw/bin/sh"),
        );
        assert_eq!(shell, Some(PathBuf::from("/run/current-system/sw/bin/sh")));
    }

    #[test]
    fn npm_lifecycle_shell_prefers_the_service_path() {
        let shell = npm_script_shell_with(
            Some(std::ffi::OsStr::new("/service/node/bin:/service/shell/bin")),
            |candidate| candidate == std::path::Path::new("/service/shell/bin/sh"),
        );
        assert_eq!(shell, Some(PathBuf::from("/service/shell/bin/sh")));
    }

    #[test]
    fn npm_update_error_is_recovered_only_by_authoritative_latest_inventory() {
        let id = ComponentId {
            kind: ComponentKind::ProviderCli,
            slot: "claude".to_owned(),
        };
        let current = ComponentInventory {
            id: id.clone(),
            state: ComponentState::Active,
            version: "2.1.226".to_owned(),
            generation: String::new(),
            digest: String::new(),
            rollback_generation: None,
            active_leases: 0,
            auth: None,
            detail: None,
            update: Some(ComponentUpdate {
                latest_version: "2.1.226".to_owned(),
                available: false,
                source: "npm registry".to_owned(),
                checked_at_ms: 1,
                installable: true,
            }),
            superseded_by: None,
        };
        assert!(npm_update_is_confirmed_by_inventory(
            &id,
            std::slice::from_ref(&current)
        ));

        let mut outdated = current.clone();
        outdated.update.as_mut().expect("release status").available = true;
        assert!(!npm_update_is_confirmed_by_inventory(
            &id,
            std::slice::from_ref(&outdated)
        ));

        let mut untrusted = current;
        untrusted.update.as_mut().expect("release status").source = "cached inventory".to_owned();
        assert!(!npm_update_is_confirmed_by_inventory(
            &id,
            std::slice::from_ref(&untrusted)
        ));
    }

    #[test]
    fn zed_supervisor_selects_only_an_exact_compatibility_pair() {
        let component = |kind, slot: &str| DesiredComponent {
            id: ComponentId {
                kind,
                slot: slot.to_owned(),
            },
            version: slot.to_owned(),
            generation: slot.to_owned(),
            artifact_url: "https://example.invalid/zed".to_owned(),
            digest: "digest".to_owned(),
            artifact_format: ArtifactFormat::Raw,
            entrypoint: None,
            signature: None,
            session_deletion_journal: None,
            probe: None,
            automatic: true,
        };
        let mismatched = vec![
            (
                component(ComponentKind::ZedAdapter, "1.2.0"),
                PathBuf::from("adapter"),
            ),
            (
                component(ComponentKind::ZedServer, "1.1.0"),
                PathBuf::from("server"),
            ),
        ];
        assert!(selected_zed_pair(&mismatched).is_none());
        let mut matched = mismatched;
        matched.push((
            component(ComponentKind::ZedServer, "1.2.0"),
            PathBuf::from("server-1.2"),
        ));
        assert_eq!(
            selected_zed_pair(&matched),
            Some((
                "1.2.0".to_owned(),
                PathBuf::from("adapter"),
                PathBuf::from("server-1.2")
            ))
        );
    }

    #[test]
    fn managed_components_define_worker_provider_commands() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-machine-provider-env-{}",
            std::process::id()
        ));
        let store = ComponentStore::new(root.clone(), None, "worker-test-bootstrap".to_owned())
            .expect("component store");
        let component = |kind, slot: &str| DesiredComponent {
            id: ComponentId {
                kind,
                slot: slot.to_owned(),
            },
            version: "v1".to_owned(),
            generation: "v1".to_owned(),
            artifact_url: "https://example.invalid/provider".to_owned(),
            digest: "digest".to_owned(),
            artifact_format: ArtifactFormat::Raw,
            entrypoint: None,
            signature: None,
            session_deletion_journal: None,
            probe: None,
            automatic: true,
        };
        for (name, desired) in [
            (
                "provider_adapter-codex",
                component(ComponentKind::ProviderAdapter, "codex"),
            ),
            (
                "provider_adapter-claude",
                component(ComponentKind::ProviderAdapter, "claude"),
            ),
            (
                "provider_cli-claude",
                component(ComponentKind::ProviderCli, "claude"),
            ),
            (
                "provider_cli-grok",
                component(ComponentKind::ProviderCli, "grok"),
            ),
        ] {
            let generation = root.join("test-generations").join(name);
            std::fs::create_dir_all(&generation).expect("generation");
            std::fs::write(
                generation.join("manifest.json"),
                serde_json::to_vec(&desired).expect("manifest"),
            )
            .expect("manifest file");
            std::fs::write(generation.join("bin"), b"test").expect("executable");
            std::os::unix::fs::symlink(&generation, root.join("active").join(name))
                .expect("active link");
        }
        let worker = root.join("release/bin/cowboy-acp-worker");
        let proxy = worker.with_file_name("cowboy-codex-app-server");
        std::fs::create_dir_all(proxy.parent().expect("proxy parent")).expect("proxy directory");
        std::fs::write(&proxy, b"test").expect("proxy executable");
        let environment =
            managed_provider_environment(&store, &worker).expect("provider environment");
        assert!(environment["COWBOY_ACP_CODEX_CMD"].ends_with("commands/codex-acp"));
        assert!(environment["COWBOY_ACP_CLAUDE_CODE_CMD"].ends_with("commands/claude-agent-acp"));
        assert!(environment["COWBOY_ACP_CLAUDE_CODE_EXECUTABLE"].ends_with("commands/claude"));
        assert!(matches!(
            std::path::Path::new(&environment["COWBOY_ACP_CLAUDE_DEEPSEEK_SHELL"])
                .file_name()
                .and_then(std::ffi::OsStr::to_str),
            Some("bash" | "zsh")
        ));
        assert!(environment["COWBOY_ACP_GROK_CMD"].ends_with("commands/grok"));
        assert_eq!(
            environment["COWBOY_ACP_GROK_ARGS"],
            detected_cli_args("grok")
        );
        assert_eq!(environment["CODEX_PATH"], proxy.display().to_string());
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn remote_launch_is_confined_to_canonical_workspace() {
        let root =
            std::env::temp_dir().join(format!("cowboy-machine-workspace-{}", std::process::id()));
        let nested = root.join("nested");
        let managed = root.join("managed");
        let managed_session = managed.join("sess-1");
        std::fs::create_dir_all(&nested).expect("workspace");
        std::fs::create_dir_all(&managed_session).expect("managed workspace");
        let workspaces = parse_workspaces(&[format!("main={}", root.display())]).expect("parse");
        // Sessions created before the root moved stay trusted under the old root.
        let roots =
            crate::session_workspace::WorktreeRoots::moved(root.join("scratch"), managed.clone());
        let ensure = |cwd: String| Frame::CoreCommand {
            command: CoreCommand::EnsureSession {
                session: StartSession {
                    agent_no: None,
                    session_id: "session".to_owned(),
                    provider: "codex".to_owned(),
                    provider_version: String::new(),
                    provider_generation_digest: String::new(),
                    provider_account_id: crate::provider_account::ProviderAccountId::default(),
                    provider_auth_generation: None,
                    provider_credential_auth_generation: None,
                    provider_behavior: None,
                    cwd,
                    agent_session_id: None,
                    system: false,
                    context_window: None,
                    auto_compact_token_limit: None,
                    cache_protection: None,
                    generation: "test".to_owned(),
                    fallback_for: None,
                    adopt_only: false,
                    execution_binding: None,
                    extensions: None,
                    mcp_plan: None,
                    native_fork: None,
                    subagent_policy: None,
                    swarm_policy: None,
                    workflow_agent_policy: None,
                    delegation_launch: None,
                    initial_config_preferences: None,
                },
            },
        };
        assert!(
            reject_untrusted_workspace(
                &ensure(nested.display().to_string()),
                &workspaces,
                &roots,
                None,
            )
            .is_none()
        );
        assert!(
            reject_untrusted_workspace(
                &ensure(managed_session.display().to_string()),
                &[],
                &roots,
                None,
            )
            .is_none()
        );
        assert!(
            reject_untrusted_workspace(
                &ensure("/definitely/not/a/workspace".to_owned()),
                &workspaces,
                &roots,
                None,
            )
            .is_some()
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn pending_workspace_becomes_usable_without_restarting_the_machine() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-machine-partial-workspaces-{}",
            std::process::id()
        ));
        let available = root.join("available");
        std::fs::create_dir_all(&available).expect("available workspace");

        let workspaces = parse_workspaces(&[
            format!("available={}", available.display()),
            format!("awaiting-sync={}", root.join("missing").display()),
        ])
        .expect("pending workspace should remain configured");
        assert_eq!(workspaces.len(), 2);
        let available_workspace = workspaces
            .iter()
            .find(|workspace| workspace.id == "available")
            .unwrap();
        assert_eq!(
            available_workspace.canonical_path,
            available.canonicalize().unwrap().display().to_string()
        );
        let pending_workspace = workspaces
            .iter()
            .find(|workspace| workspace.id == "awaiting-sync")
            .unwrap();
        assert_eq!(
            pending_workspace.canonical_path,
            root.canonicalize()
                .unwrap()
                .join("missing")
                .display()
                .to_string()
        );

        let synchronized = root.join("missing");
        std::fs::create_dir(&synchronized).expect("synchronize pending workspace");
        let synchronized = synchronized.canonicalize().unwrap();
        assert!(workspace_path_allowed(
            &synchronized,
            &workspaces,
            &crate::session_workspace::WorktreeRoots::single(root.join("unrelated-managed-root"))
        ));
        assert!(parse_workspaces(&["relative=missing".to_owned()]).is_err());
        assert!(parse_workspaces(&["parent=/tmp/../pending".to_owned()]).is_err());

        let file = root.join("not-a-directory");
        std::fs::write(&file, "not a workspace").expect("workspace-shaped file");
        assert!(parse_workspaces(&[format!("file={}", file.display())]).is_err());

        #[cfg(unix)]
        {
            let pending_link = root.join("pending-link");
            let pending = parse_workspaces(&[format!("link={}", pending_link.display())])
                .expect("pending link path");
            let outside = root.with_extension("outside");
            std::fs::create_dir(&outside).expect("outside workspace");
            std::os::unix::fs::symlink(&outside, &pending_link).expect("late workspace symlink");
            assert!(!workspace_path_allowed(
                &outside.canonicalize().unwrap(),
                &pending,
                &crate::session_workspace::WorktreeRoots::single(
                    root.join("unrelated-managed-root")
                )
            ));
            std::fs::remove_dir_all(outside).expect("cleanup outside workspace");
        }

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn workspace_display_paths_do_not_change_identity() {
        let root = tempfile::tempdir().expect("workspace fixture");
        let path = root.path().join("workspaces.json");
        let mut value = serde_json::json!({
            "version": 1,
            "revision": "mapped",
            "workspaces": [format!("opaque={}", root.path().display())],
            "display_names": {"opaque": "hawk/columbus/cowboy"}
        });
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let snapshot = load_workspace_snapshot(&path, &[]).unwrap();
        assert_eq!(snapshot.workspaces[0].id, "opaque");
        assert_eq!(snapshot.workspaces[0].display_name, "hawk/columbus/cowboy");
        value["display_names"] = serde_json::json!({"unknown": "hawk/columbus"});
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load_workspace_snapshot(&path, &[]).is_err());
        value["display_names"] = serde_json::json!({"opaque": "\n"});
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load_workspace_snapshot(&path, &[]).is_err());
    }

    #[test]
    fn missing_workspace_file_uses_cli_compatibility_values() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-machine-workspace-fallback-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("workspace");
        let snapshot = load_workspace_snapshot(
            &root.join("missing.json"),
            &[format!("fallback={}", root.display())],
        )
        .expect("fallback workspace");
        assert_eq!(snapshot.revision, None);
        assert_eq!(snapshot.workspaces[0].id, "fallback");
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn declarative_workspace_config_reloads_atomically() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-machine-workspace-reload-{}",
            std::process::id()
        ));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).expect("first workspace");
        std::fs::create_dir_all(&second).expect("second workspace");
        let path = root.join("workspaces.json");
        let write_config = |version: u16, revision: &str, workspace: &std::path::Path| {
            std::fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({
                    "version": version,
                    "revision": revision,
                    "workspaces": [format!("project={}", workspace.display())]
                }))
                .expect("serialize workspace config"),
            )
            .expect("write workspace config");
        };
        write_config(1, "revision-one", &first);
        let config = WorkspaceConfig::new(path.clone(), Vec::new(), None).expect("initial config");
        let updates = config.subscribe();
        assert_eq!(
            config.snapshot().workspaces[0].canonical_path,
            first.canonicalize().unwrap().display().to_string()
        );

        write_config(1, "revision-two", &second);
        let reloaded = config.reload().expect("reload config");
        assert_eq!(reloaded.revision.as_deref(), Some("revision-two"));
        assert_eq!(
            reloaded.workspaces[0].canonical_path,
            second.canonicalize().unwrap().display().to_string()
        );
        assert!(updates.has_changed().expect("workspace update channel"));

        write_config(2, "unsupported", &first);
        assert!(config.reload().is_err());
        assert_eq!(config.snapshot().revision.as_deref(), Some("revision-two"));
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn code_adapter_prefers_active_component_and_falls_back_to_bootstrap() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-machine-code-adapter-selection-{}",
            std::process::id()
        ));
        let active = root.join("components/commands/cowboy-code-adapter");
        let bootstrap = root.join("bootstrap/cowboy-code-adapter");
        std::fs::create_dir_all(active.parent().unwrap()).expect("active directory");
        std::fs::create_dir_all(bootstrap.parent().unwrap()).expect("bootstrap directory");
        std::fs::write(&bootstrap, "bootstrap").expect("bootstrap adapter");

        assert_eq!(
            select_code_adapter_executable(&active, &bootstrap),
            Some(bootstrap.canonicalize().unwrap())
        );

        std::fs::write(&active, "active").expect("active adapter");
        assert_eq!(
            select_code_adapter_executable(&active, &bootstrap),
            Some(active.canonicalize().unwrap())
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn a_session_workspace_registered_before_a_storage_move_remains_admitted() {
        let root = tempfile::tempdir().unwrap();
        let moved = root.path().join("moved");
        let alias = root.path().join("alias");
        let other = root.path().join("other");
        std::fs::create_dir(&moved).unwrap();
        std::fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&moved, &alias).unwrap();
        let workspaces = vec![crate::machine_protocol::MachineWorkspace {
            id: "project".to_owned(),
            display_name: "Project".to_owned(),
            canonical_path: alias.display().to_string(),
        }];
        super::validate_session_workspace_root(&alias.display().to_string(), &workspaces).unwrap();
        super::validate_session_workspace_root(&moved.display().to_string(), &workspaces).unwrap();
        assert!(
            super::validate_session_workspace_root(&other.display().to_string(), &workspaces)
                .is_err()
        );
    }

    #[test]
    fn code_adapter_trusts_the_managed_worktree_root() {
        let workspaces = vec![crate::machine_protocol::MachineWorkspace {
            id: "project".to_owned(),
            display_name: "Project".to_owned(),
            canonical_path: "/work/project".to_owned(),
        }];
        assert_eq!(
            code_adapter_trusted_roots(
                &machine_worktree_roots(None, Path::new("/state")),
                &workspaces
            ),
            vec![
                PathBuf::from("/state/worktrees"),
                PathBuf::from("/work/project")
            ]
        );
        assert_eq!(
            code_adapter_trusted_roots(
                &machine_worktree_roots(
                    Some(PathBuf::from("/scratch/sessions")),
                    Path::new("/state")
                ),
                &workspaces
            ),
            vec![
                PathBuf::from("/scratch/sessions"),
                PathBuf::from("/state/worktrees"),
                PathBuf::from("/work/project")
            ]
        );
    }

    #[test]
    fn execution_env_admits_only_distinct_operator_names() {
        assert_eq!(
            validate_execution_env(vec![
                "COLUMBUS_WORKTREE_ROOT".to_owned(),
                "BUN_INSTALL_CACHE_DIR".to_owned()
            ])
            .unwrap(),
            ["COLUMBUS_WORKTREE_ROOT", "BUN_INSTALL_CACHE_DIR"]
        );
        for name in [
            "PATH",
            "COWBOY_LOGS_DIR",
            "CODEX_HOME",
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "LD_PRELOAD",
            "bun_install_cache_dir",
            "",
        ] {
            assert!(
                validate_execution_env(vec![name.to_owned()]).is_err(),
                "{name}"
            );
        }
        assert!(
            validate_execution_env(vec![
                "BUN_INSTALL_CACHE_DIR".to_owned(),
                "BUN_INSTALL_CACHE_DIR".to_owned()
            ])
            .is_err()
        );
        let too_many = (0..=crate::execution_target_environment::MAX
            - crate::execution_target_environment::BASE.len())
            .map(|index| format!("TOOL_ROOT_{index}"))
            .collect();
        assert!(validate_execution_env(too_many).is_err());
    }
}

#[cfg(test)]
mod workspace_identity_tests {
    use super::{WorkspaceConfig, workspace_identity};

    fn write_configuration(path: &std::path::Path, roots: &[String], revision: &str) {
        std::fs::write(
            path,
            serde_json::to_vec(&serde_json::json!({
                "version": 1, "revision": revision, "workspaces": roots,
            }))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn unadvertised_configuration_aba_cannot_revive_an_original_identity() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let kept = tempfile::tempdir().unwrap();
        let file = root.path().join("workspaces.json");
        let original = vec![
            format!("main={}", root.path().display()),
            format!("kept={}", kept.path().display()),
        ];
        // Removal, path replacement and logical-id replacement all terminate
        // the binding even if neither intermediate state is advertised.
        for replacement in [
            vec![original[1].clone()],
            vec![
                format!("main={}", other.path().display()),
                original[1].clone(),
            ],
            vec![
                format!("renamed={}", root.path().display()),
                original[1].clone(),
            ],
        ] {
            write_configuration(&file, &original, "original");
            let config = WorkspaceConfig::new(file.clone(), vec![], None).unwrap();
            let mut subscriber = config.subscribe();
            let (snapshot, first) = config.advertisement();
            let main = first
                .iter()
                .find(|entry| entry.workspace_id == "main")
                .unwrap();
            let stable = first
                .iter()
                .find(|entry| entry.workspace_id == "kept")
                .unwrap();
            let path = snapshot
                .workspaces
                .iter()
                .find(|entry| entry.id == "main")
                .unwrap()
                .canonical_path
                .clone();
            write_configuration(&file, &replacement, "intermediate");
            config.reload().unwrap();
            assert!(
                config
                    .identities()
                    .lock()
                    .verify(&path, &main.incarnation)
                    .is_err()
            );
            write_configuration(&file, &original, "original");
            config.reload().unwrap();
            // The subscriber sees precisely the original configuration again.
            assert_eq!(*subscriber.borrow_and_update(), snapshot);
            assert!(
                config
                    .identities()
                    .lock()
                    .verify(&path, &main.incarnation)
                    .is_err()
            );
            let (_, last) = config.advertisement();
            assert_ne!(
                last.iter()
                    .find(|entry| entry.workspace_id == "main")
                    .unwrap(),
                main
            );
            assert_eq!(
                last.iter()
                    .find(|entry| entry.workspace_id == "kept")
                    .unwrap(),
                stable
            );
            assert!(
                config
                    .identities()
                    .lock()
                    .verify(&path, &main.incarnation)
                    .is_err()
            );
        }
    }

    #[test]
    fn revision_only_and_rejected_configuration_preserve_live_root_identity() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("workspaces.json");
        let roots = vec![format!("main={}", root.path().display())];
        write_configuration(&file, &roots, "first");
        let config = WorkspaceConfig::new(file.clone(), vec![], None).unwrap();
        let (_, first) = config.advertisement();
        write_configuration(&file, &roots, "second");
        config.reload().unwrap();
        assert_eq!(config.advertisement().1, first);
        std::fs::write(&file, b"invalid configuration").unwrap();
        assert!(config.reload().is_err());
        assert_eq!(config.advertisement().1, first);
    }

    /// Every workspace-configuration subscriber restarts the Code adapter, so
    /// a replaced root object must not look like a configuration change. It
    /// changes no trusted path, and the adapter resolves each request's root
    /// from scratch. Fails if root identities rejoin the watched snapshot.
    #[test]
    fn replacing_a_root_object_is_not_a_workspace_configuration_change() {
        let parent = tempfile::tempdir().expect("temp");
        let root = parent.path().join("root");
        std::fs::create_dir(&root).expect("create");
        let config = WorkspaceConfig::new(
            parent.path().join("absent-configuration.json"),
            vec![format!("main={}", root.display())],
            None,
        )
        .expect("configuration");
        let updates = config.subscribe();
        config.reload().expect("reload");
        let (_, first) = config.advertisement();
        assert_eq!(first.len(), 1);
        assert!(!updates.has_changed().expect("channel"));

        std::fs::remove_dir_all(&root).expect("remove");
        std::fs::create_dir(&root).expect("recreate");
        config.reload().expect("reload");
        let (_, second) = config.advertisement();
        assert_ne!(second[0].incarnation, first[0].incarnation);
        assert!(
            !updates.has_changed().expect("channel"),
            "a replaced root object must not recycle the Code adapter"
        );

        // A genuine configuration change still notifies subscribers.
        let other = parent.path().join("other");
        std::fs::create_dir(&other).expect("create");
        let file = parent.path().join("workspaces.json");
        let document = |roots: &str, revision: &str| {
            format!(r#"{{"version":1,"revision":"{revision}","workspaces":[{roots}]}}"#)
        };
        std::fs::write(
            &file,
            document(&format!("\"main={}\"", root.display()), "one"),
        )
        .expect("write");
        let changed = WorkspaceConfig::new(file.clone(), Vec::new(), None).expect("configuration");
        let changed_updates = changed.subscribe();
        changed.reload().expect("reload");
        assert!(!changed_updates.has_changed().expect("channel"));
        std::fs::write(
            &file,
            document(
                &format!("\"main={}\",\"other={}\"", root.display(), other.display()),
                "two",
            ),
        )
        .expect("write");
        changed.reload().expect("reload");
        assert!(changed_updates.has_changed().expect("channel"));
    }

    /// The advertisement path and the adapter path share one registry, so an
    /// advertised identity is immediately enforceable and nothing else is.
    #[test]
    fn advertised_identities_come_from_the_registry_the_adapter_checks() {
        let parent = tempfile::tempdir().expect("temp");
        let root = parent.path().join("root");
        std::fs::create_dir(&root).expect("create");
        let config = WorkspaceConfig::new(
            parent.path().join("absent-configuration.json"),
            vec![format!("main={}", root.display())],
            None,
        )
        .expect("configuration");
        config.reload().expect("reload");
        let (snapshot, advertised) = config.advertisement();
        let shared: workspace_identity::SharedRootIdentities = config.identities();
        let canonical = &snapshot.workspaces[0].canonical_path;
        assert!(
            shared
                .lock()
                .verify(canonical, &advertised[0].incarnation)
                .is_ok()
        );
        assert!(shared.lock().verify(canonical, "other-value").is_err());
    }

    #[test]
    fn matrix_machine_cli_env_child() {
        use clap::Parser as _;
        use std::path::PathBuf;

        let Ok(mode) = std::env::var("COWBOY_TEST_MACHINE_NAMESPACE") else {
            return;
        };
        let args = super::Args::try_parse_from(["matrix-machine"]).unwrap();
        let expected = if mode == "legacy" {
            "/legacy-state"
        } else {
            "/matrix-state"
        };
        assert_eq!(args.state_dir, PathBuf::from(expected));
        assert_eq!(
            args.controller_url.as_deref(),
            Some(if mode == "legacy" {
                "https://cowboy.example"
            } else {
                "https://matrix.example"
            })
        );
        let explicit =
            super::Args::try_parse_from(["cowboy-machine", "--state-dir", "/explicit-state"])
                .unwrap();
        assert_eq!(explicit.state_dir, PathBuf::from("/explicit-state"));
        assert_eq!(std::env::var("ZION_CONFIG").as_deref(), Ok("memory"));
    }

    #[test]
    fn matrix_machine_cli_prefers_canonical_values_but_keeps_legacy_flags() {
        for mode in ["legacy", "matrix", "both"] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "machine_cli::workspace_identity_tests::matrix_machine_cli_env_child",
                ])
                .env_clear()
                .env("COWBOY_TEST_MACHINE_NAMESPACE", mode)
                .env("ZION_CONFIG", "memory");
            if mode != "matrix" {
                command
                    .env("COWBOY_MACHINE_STATE_DIR", "/legacy-state")
                    .env("COWBOY_MACHINE_CONTROLLER_URL", "https://cowboy.example");
            }
            if mode != "legacy" {
                command
                    .env("MATRIX_MACHINE_STATE_DIR", "/matrix-state")
                    .env("MATRIX_MACHINE_CONTROLLER_URL", "https://matrix.example");
            }
            let result = command.output().unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{mode}: {} {}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr),
            );
        }
    }

    #[test]
    fn host_ipv4_only_egress_flag_parses_defaults_and_overrides() {
        use clap::FromArgMatches as _;
        use clap::builder::TypedValueParser as _;

        // Strip ambient COWBOY_MACHINE_HOST_IPV4_ONLY_EGRESS* bindings from a
        // cloned Command so default assertions stay deterministic even on hosts
        // that export the opt-in in their live environment.
        let clean_cmd = || {
            <super::Args as clap::CommandFactory>::command()
                .mut_arg("host_ipv4_only_egress", |a| a.env(""))
                .mut_arg("host_ipv4_only_egress_systemctl", |a| a.env(""))
        };

        let default_matches = clean_cmd()
            .try_get_matches_from([
                "cowboy-machine",
                "--controller-url",
                "http://127.0.0.1:4201",
            ])
            .expect("default matches");
        let default_args = super::Args::from_arg_matches(&default_matches).expect("default args");
        assert!(!default_args.host_ipv4_only_egress);
        assert_eq!(
            default_args.host_ipv4_only_egress_systemctl,
            std::path::PathBuf::from(crate::machine_broker::DEFAULT_HOST_IPV4_ONLY_SYSTEMCTL)
        );

        let enabled_matches = clean_cmd()
            .try_get_matches_from([
                "cowboy-machine",
                "--controller-url",
                "http://127.0.0.1:4201",
                "--host-ipv4-only-egress",
                "--host-ipv4-only-egress-systemctl",
                "/nix/store/test-systemd/bin/systemctl",
            ])
            .expect("enabled matches");
        let enabled_flag = super::Args::from_arg_matches(&enabled_matches).expect("flag enabled");
        assert!(enabled_flag.host_ipv4_only_egress);
        assert_eq!(
            enabled_flag.host_ipv4_only_egress_systemctl,
            std::path::PathBuf::from("/nix/store/test-systemd/bin/systemctl")
        );

        // Verify the declared env bindings and standard clap bool parser
        // (`"true"` / `"false"`), matching the `"true"` literal in NixOS.
        let mut cmd = <super::Args as clap::CommandFactory>::command();
        cmd.build();
        let arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "host_ipv4_only_egress")
            .expect("host_ipv4_only_egress arg");
        assert_eq!(
            arg.get_env().and_then(|e| e.to_str()),
            Some(crate::config::compat::env_name(
                "MATRIX_MACHINE_HOST_IPV4_ONLY_EGRESS",
                "COWBOY_MACHINE_HOST_IPV4_ONLY_EGRESS"
            ))
        );
        let systemctl_arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "host_ipv4_only_egress_systemctl")
            .expect("host_ipv4_only_egress_systemctl arg");
        assert_eq!(
            systemctl_arg.get_env().and_then(|e| e.to_str()),
            Some(crate::config::compat::env_name(
                "MATRIX_MACHINE_HOST_IPV4_ONLY_EGRESS_SYSTEMCTL",
                "COWBOY_MACHINE_HOST_IPV4_ONLY_EGRESS_SYSTEMCTL"
            ))
        );
        let parser = clap::builder::BoolValueParser::new();
        assert_eq!(
            parser
                .parse_ref(&cmd, Some(arg), std::ffi::OsStr::new("true"))
                .ok(),
            Some(true)
        );
        assert_eq!(
            parser
                .parse_ref(&cmd, Some(arg), std::ffi::OsStr::new("false"))
                .ok(),
            Some(false)
        );
        assert!(
            parser
                .parse_ref(&cmd, Some(arg), std::ffi::OsStr::new("1"))
                .is_err()
        );
    }
}
