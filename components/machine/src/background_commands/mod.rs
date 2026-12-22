//! Target Machine standalone background-command manager (`Machine 57+`,
//! `docs/antigravity-d3-background-commands.md`).
//!
//! Completely independent of `execution_host` keeper, `execution.sock`, OVH
//! runtime workers, and `Runtime` protocol. Runs each command inside its own
//! `cowboy-background.slice/cowboy-bg-<id>.service` transient unit.

use crate::failure_signals::{observe, observed};
use signal_codes::SignalCode;
#[cfg(target_os = "linux")]
mod evidence;
pub mod init;
mod progress;
pub(crate) mod raw;
pub mod runner;
pub mod storage;
pub mod systemd;
pub mod validate;
pub mod verify;

#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use parking_lot::Mutex;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc};

use crate::machine_protocol::MachineEvent;
use crate::machine_protocol::background_command::{
    Capability, Command, MAX_READ_BYTES, MAX_READ_WAIT_MS, ReconcileEntry, Response, Scope,
    TerminalReport, TerminalStatus, valid_command_id,
};
use storage::{ClaimKind, ManifestV1, NamespaceStore, RunnerSpecV1, SCHEMA_VERSION, sanitize_str};
use systemd::{UnitState, unit_name};

/// Default Machine-wide concurrent background-command cap.
pub const DEFAULT_MAX_CONCURRENT_PER_MACHINE: u16 = 8;

/// Bound session `(workspace_root, source_path)` plus storage environment.
pub type SessionBindingContext = (
    Option<(PathBuf, Option<PathBuf>)>,
    std::collections::BTreeMap<String, String>,
);

/// Callback used by `Manager` to resolve authoritative Target Machine context
/// (registered workspaces, `worktree_roots`, active `execution_manager` binding).
pub struct TargetContext {
    pub bound_workspace: Option<(PathBuf, Option<PathBuf>)>,
    pub registered_workspaces: Vec<PathBuf>,
    pub worktree_roots: Vec<PathBuf>,
    pub storage_environment: std::collections::BTreeMap<String, String>,
    /// The file view of an isolated session; its commands run inside it too.
    /// An error is why it is unknown: nothing may start then.
    pub view: std::result::Result<Option<SessionView>, String>,
}

pub type SandboxArguments = dyn Fn(&std::path::Path) -> Vec<std::ffi::OsString> + Send + Sync;

/// How a command of an isolated session enters the session's file view.
#[derive(Clone)]
pub struct SessionView {
    pub sandbox: PathBuf,
    /// What the sandbox takes before a command, given its working directory.
    pub arguments: Arc<SandboxArguments>,
}

impl SessionView {
    /// The whole command line that runs `command` in the view, from inside a
    /// background command's own containment.
    ///
    /// # Errors
    /// A path that is not text.
    pub fn wrap(&self, cwd: &std::path::Path, command: Vec<String>) -> Result<Vec<String>> {
        std::iter::once(self.sandbox.clone().into_os_string())
            .chain((self.arguments)(cwd))
            .map(|argument| {
                argument
                    .into_string()
                    .map_err(|path| anyhow::anyhow!("the file view holds {path:?}, not text"))
            })
            .chain(command.into_iter().map(Ok))
            .collect()
    }
}

/// The program a command starts with, and its arguments when a view wraps it.
fn shell_in(
    view: Option<SessionView>,
    cwd: &std::path::Path,
    command: &str,
) -> Result<(PathBuf, Option<Vec<String>>)> {
    let shell = validate::resolve_shell();
    let Some(view) = view else {
        return Ok((shell, None));
    };
    let inner = vec![shell.display().to_string(), "-c".into(), command.into()];
    let argv = view.wrap(cwd, inner)?;
    Ok((view.sandbox, Some(argv)))
}

/// Configuration for `Manager`.
#[derive(Debug, Clone)]
pub struct ManagerConfig {
    pub state_dir: PathBuf,
    pub service_id: String,
    pub machine_id: String,
    pub machine_tmpdir: PathBuf,
    pub gate_slots_dir: PathBuf,
    pub external_sockets: Vec<PathBuf>,
    pub extra_environment: Vec<String>,
    pub max_concurrent: u16,
    pub runner_binary: PathBuf,
}

impl ManagerConfig {
    #[must_use]
    pub fn default_tmpdir() -> PathBuf {
        std::env::var_os("TMPDIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }

    #[cfg(target_os = "linux")]
    fn prepare_probe(&self, probe_id: &str) -> Result<(tempfile::TempDir, RunnerSpecV1)> {
        use std::os::unix::fs::PermissionsExt as _;

        let root = self.machine_tmpdir.join("cowboy-bg-probe");
        std::fs::create_dir_all(&root)?;
        // Own this directory before any fallible spec/result I/O, including
        // the early returns on a failed self-probe. The ID is already random.
        let probe_dir = tempfile::Builder::new()
            .prefix(probe_id)
            .rand_bytes(0)
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        let env = validate::build_environment(
            &self.extra_environment,
            std::collections::BTreeMap::new(),
        )?;
        let spec = RunnerSpecV1 {
            schema: SCHEMA_VERSION,
            command_id: probe_id.to_owned(),
            session_id: "self-probe".to_owned(),
            account_id: String::new(),
            // The host probe directory may be under /tmp, which PID 1
            // overmounts. Only the fresh private /tmp is always visible.
            workspace_root: PathBuf::from("/tmp"),
            source_path: None,
            cwd: PathBuf::from("/tmp"),
            shell: validate::resolve_shell(),
            command: "echo probe-ok".to_owned(),
            environment: env,
            deadline_ms: unix_ms() + 15_000,
            state_dir: self.state_dir.clone(),
            machine_tmpdir: self.machine_tmpdir.clone(),
            gate_slots_dir: self.gate_slots_dir.clone(),
            external_sockets: self.external_sockets.clone(),
            output_path: probe_dir.path().join("probe.out"),
            result_path: probe_dir.path().join("probe.result.json"),
            test_cgroup_root: None,
            extra_ro_mounts: Vec::new(),
            argv_override: None,
            lease_file: None,
        };
        Ok((probe_dir, spec))
    }
}

#[cfg(target_os = "linux")]
fn check_probe_result(path: &std::path::Path) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let res: storage::RunnerResultV1 = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        res.status == TerminalStatus::Completed
            && res.exit_code == Some(0)
            && res.cleanup_confirmed,
        "self-probe command failed: status={:?} exit={:?} reason={:?}",
        res.status,
        res.exit_code,
        res.reason
    );
    Ok(())
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

struct LiveJob {
    session_id: String,
    account_id: String,
    terminal_notify: Arc<Notify>,
    progress_until: Option<tokio::time::Instant>,
}

struct LiveState {
    jobs: HashMap<String, LiveJob>,
    reserved: HashSet<String>,
}

/// Standalone Target Machine background-command manager.
pub struct Manager {
    config: ManagerConfig,
    store: NamespaceStore,
    capability: Mutex<Capability>,
    live: Mutex<LiveState>,
    id_locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    loops_started: AtomicBool,
    events_tx: Mutex<Option<mpsc::UnboundedSender<MachineEvent>>>,
}

/// Whether a self-probe failure differs from the last one reported. A host that
/// deliberately has no background slice (a runtime-only Machine) stays not ready
/// for its whole lifetime, so an unchanged reason is reported once, not on
/// every retry.
pub(crate) fn first_report(reported: &mut Option<String>, detail: &str) -> bool {
    if reported.as_deref() == Some(detail) {
        return false;
    }
    *reported = Some(detail.to_owned());
    true
}

impl Manager {
    pub fn new(config: ManagerConfig) -> Result<Arc<Self>> {
        let store =
            NamespaceStore::open(&config.state_dir, &config.service_id, &config.machine_id)?;
        let cap = Capability {
            ready: false,
            max_concurrent: config.max_concurrent,
            detail: Some("self-probe pending".to_owned()),
        };
        Ok(Arc::new(Self {
            config,
            store,
            capability: Mutex::new(cap),
            live: Mutex::new(LiveState {
                jobs: HashMap::new(),
                reserved: HashSet::new(),
            }),
            id_locks: Mutex::new(HashMap::new()),
            loops_started: AtomicBool::new(false),
            events_tx: Mutex::new(None),
        }))
    }

    fn emit_event(&self, event: MachineEvent) {
        if let Some(tx) = self.events_tx.lock().as_ref() {
            let _ = tx.send(event);
        }
    }

    fn emit_event_or(&self, fallback: &mpsc::UnboundedSender<MachineEvent>, event: MachineEvent) {
        if let Some(tx) = self.events_tx.lock().as_ref() {
            let _ = tx.send(event);
        } else {
            let _ = fallback.send(event);
        }
    }

    fn try_reserve_slot(&self, command_id: &str) -> bool {
        let mut live = self.live.lock();
        if live.jobs.contains_key(command_id) || live.reserved.contains(command_id) {
            return true;
        }
        if live.jobs.len() + live.reserved.len() >= usize::from(self.config.max_concurrent) {
            return false;
        }
        live.reserved.insert(command_id.to_owned());
        true
    }

    fn release_reserved_slot(&self, command_id: &str) {
        self.live.lock().reserved.remove(command_id);
    }

    fn promote_slot_to_live(&self, command_id: String, job: LiveJob) {
        let mut live = self.live.lock();
        live.reserved.remove(&command_id);
        live.jobs.insert(command_id, job);
    }

    /// Construct a standalone background-command manager from Machine CLI wiring.
    pub fn from_machine_cli(
        state_dir: PathBuf,
        service_id: Option<String>,
        machine_id: String,
        sockets: impl IntoIterator<Item = Option<PathBuf>>,
        extra_environment: Vec<String>,
    ) -> Result<Arc<Self>> {
        let external_sockets = sockets.into_iter().flatten().collect();
        let runner_binary =
            std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cowboy-machine"));
        Self::new(ManagerConfig {
            state_dir,
            service_id: service_id.unwrap_or_else(|| "unassigned".to_owned()),
            machine_id,
            machine_tmpdir: ManagerConfig::default_tmpdir(),
            gate_slots_dir: PathBuf::from("/tmp/cowboy-gate-slots"),
            external_sockets,
            extra_environment,
            max_concurrent: DEFAULT_MAX_CONCURRENT_PER_MACHINE,
            runner_binary,
        })
    }

    /// Attach a Controller connection speaking Machine 57+.
    /// Runs startup recovery and the retryable self-probe loop at most once per
    /// `Manager` lifetime; reconnects update the outbound channel and resend
    /// the current capability without spawning duplicate loops or re-sweeping.
    pub fn attach_controller_connection(
        self: &Arc<Self>,
        protocol: u16,
        events: &mpsc::UnboundedSender<MachineEvent>,
    ) {
        if protocol < crate::machine_protocol::BACKGROUND_COMMANDS_PROTOCOL_VERSION {
            return;
        }
        *self.events_tx.lock() = Some(events.clone());
        if self.loops_started.swap(true, Ordering::AcqRel) {
            let cap = self.capability();
            let _ = events.send(MachineEvent::BackgroundCommandCapability {
                capability: cap,
                observed_at_ms: unix_ms(),
            });
            return;
        }
        let manager = Arc::clone(self);
        let initial_events = events.clone();
        tokio::spawn(async move {
            if let Err(err) = manager.recover(initial_events.clone()).await {
                tracing::warn!(%err, "background command recovery failed");
            }
            let _probe = manager.spawn_self_probe_loop(initial_events);
        });
    }

    #[must_use]
    pub fn capability(&self) -> Capability {
        self.capability.lock().clone()
    }

    #[must_use]
    pub fn store(&self) -> &NamespaceStore {
        &self.store
    }

    /// Directly mark capability ready (for Linux tests with custom harnesses).
    #[cfg(test)]
    pub fn set_capability_for_test(&self, ready: bool, detail: Option<String>) {
        let mut cap = self.capability.lock();
        cap.ready = ready;
        cap.detail = detail;
    }

    fn id_lock(&self, command_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.id_locks.lock();
        Arc::clone(
            locks
                .entry(command_id.to_owned())
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        )
    }

    /// Run one containment & slice self-probe (`cowboy-background.slice`
    /// `FragmentPath` + finite limits + disposable probe unit).
    pub async fn run_self_probe(&self) -> Capability {
        let outcome = self.probe_once().await;
        let cap = match outcome {
            Ok(()) => Capability {
                ready: true,
                max_concurrent: self.config.max_concurrent,
                detail: None,
            },
            Err(err) => Capability {
                ready: false,
                max_concurrent: self.config.max_concurrent,
                detail: Some(sanitize_str(&format!("{err:#}"))),
            },
        };
        *self.capability.lock() = cap.clone();
        cap
    }

    async fn probe_once(&self) -> Result<()> {
        #[cfg(not(target_os = "linux"))]
        {
            anyhow::bail!("background commands require Linux");
        }
        #[cfg(target_os = "linux")]
        {
            systemd::verify_background_slice_configured().await?;
            let probe_id = format!("bg-probe-{}", uuid::Uuid::new_v4().simple());
            let (probe_dir, spec) = self.config.prepare_probe(&probe_id)?;
            let spec_path = probe_dir.path().join("probe.spec.json");
            storage::write_atomic_json(&spec_path, &spec)?;
            let probe_unit = systemd::probe_unit_name(self.store.namespace_tag(), &probe_id);
            let unit =
                systemd::start_unit(&self.config.runner_binary, &probe_unit, &spec_path).await?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            loop {
                if spec.result_path.exists() {
                    return check_probe_result(&spec.result_path);
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = systemd::stop_unit(&unit).await;
                    anyhow::bail!("self-probe timed out");
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }

    /// Spawn the retryable self-probe background task for reboot convergence:
    /// retries with exponential backoff (`5s -> 10s -> 30s -> 60s`) whenever
    /// `ready == false` and emits `MachineEvent::BackgroundCommandCapability`
    /// upon convergence.
    pub fn spawn_self_probe_loop(
        self: &Arc<Self>,
        events: mpsc::UnboundedSender<MachineEvent>,
    ) -> tokio::task::JoinHandle<()> {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut backoff_secs = 5u64;
            let mut reported = None;
            loop {
                let cap = manager.run_self_probe().await;
                let event = MachineEvent::BackgroundCommandCapability {
                    capability: cap.clone(),
                    observed_at_ms: unix_ms(),
                };
                if manager.events_tx.lock().is_some() {
                    manager.emit_event(event);
                } else {
                    let _ = events.send(event);
                }
                if cap.ready {
                    tracing::info!(
                        max_concurrent = cap.max_concurrent,
                        "background-command self-probe ready"
                    );
                    return;
                }
                if first_report(&mut reported, cap.detail.as_deref().unwrap_or("unknown")) {
                    tracing::warn!(
                        detail = cap.detail.as_deref().unwrap_or("unknown"),
                        retry_secs = backoff_secs,
                        "background-command self-probe not yet ready; retrying"
                    );
                }
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                backoff_secs = (backoff_secs * 2).min(60);
            }
        })
    }

    /// Recover on `cowboy-machine` startup: adopt still-active `cowboy-bg-*.service`
    /// units from manifests, import completed `results/<id>.json`, settle OOM/exited
    /// units, and stop any orphaned `cowboy-bg-*.service` unit lacking a manifest.
    pub async fn recover(
        self: &Arc<Self>,
        events: mpsc::UnboundedSender<MachineEvent>,
    ) -> Result<()> {
        let ids = self.store.list_manifest_ids()?;
        let mut known_units = std::collections::HashSet::new();
        for id in ids {
            let Ok(Some(mut manifest)) = self.store.read_manifest(&id) else {
                continue;
            };
            known_units.insert(manifest.unit_name.clone());
            if manifest.terminal.is_some() {
                continue;
            }
            if let Ok(Some(result)) = self.store.read_runner_result(&id) {
                let report = result.into_report();
                manifest.terminal = Some(report.clone());
                observe(
                    self.store.write_manifest(&manifest),
                    SignalCode::CowboyBackgroundCommandPersistenceFailed,
                    "manifest",
                );
                let _ = events.send(MachineEvent::BackgroundCommandTerminal {
                    report: Box::new(report),
                });
                continue;
            }
            match systemd::query_unit_state(&manifest.unit_name).await {
                Ok(UnitState::Active) => {
                    let already_live = self.live.lock().jobs.contains_key(&id);
                    if !already_live {
                        let notify = Arc::new(Notify::new());
                        self.live.lock().jobs.insert(
                            id.clone(),
                            LiveJob {
                                session_id: manifest.session_id.clone(),
                                account_id: manifest.account_id.clone(),
                                terminal_notify: Arc::clone(&notify),
                                progress_until: None,
                            },
                        );
                        self.spawn_unit_watcher(id, manifest.unit_name, notify, events.clone());
                    }
                }
                Ok(state) => {
                    let reason = match state {
                        UnitState::FailedOom => "oom_killed",
                        _ => "unit_exited",
                    };
                    let report = TerminalReport {
                        command_id: id.clone(),
                        session_id: manifest.session_id.clone(),
                        status: TerminalStatus::Interrupted,
                        exit_code: None,
                        reason: Some(reason.to_owned()),
                        cleanup_confirmed: true,
                        output_tail: self
                            .store
                            .read_output_slice(&id, 0, storage::REPORT_TAIL_BYTES)
                            .map(|(s, _)| s)
                            .unwrap_or_default(),
                        output_total_bytes: 0,
                        output_truncated: false,
                        finished_at_ms: unix_ms(),
                    };
                    manifest.terminal = Some(report.clone());
                    observe(
                        self.store.write_manifest(&manifest),
                        SignalCode::CowboyBackgroundCommandPersistenceFailed,
                        "manifest",
                    );
                    let _ = events.send(MachineEvent::BackgroundCommandTerminal {
                        report: Box::new(report),
                    });
                }
                Err(err) => {
                    tracing::warn!(command_id = %id, %err, "failed querying recovered bg unit");
                }
            }
        }
        // Stop any orphaned `cowboy-bg-<ns_tag>-*.service` unit with no manifest
        // in THIS namespace, re-checking manifests and in-flight starts first so
        // concurrent Starts are never killed. Probe units are already excluded.
        let ns_tag = self.store.namespace_tag();
        if let Ok(active_units) = systemd::list_active_bg_units(ns_tag).await {
            let prefix = format!("{}{ns_tag}-", systemd::UNIT_PREFIX);
            for unit in active_units {
                if known_units.contains(&unit) {
                    continue;
                }
                if let Some(cmd_id) = unit
                    .strip_prefix(&prefix)
                    .and_then(|s| s.strip_suffix(".service"))
                {
                    let live = self.live.lock();
                    if live.jobs.contains_key(cmd_id) || live.reserved.contains(cmd_id) {
                        continue;
                    }
                    drop(live);
                    if matches!(self.store.read_manifest(cmd_id), Ok(Some(_))) {
                        continue;
                    }
                }
                tracing::warn!(unit, "stopping orphaned cowboy-bg unit without manifest");
                let _ = systemd::stop_unit(&unit).await;
            }
        }
        observe(
            self.store.gc(unix_ms()),
            SignalCode::CowboyBackgroundCommandPersistenceFailed,
            "gc",
        );
        Ok(())
    }

    /// Dispatch one `MachineCommand::BackgroundCommand`.
    pub async fn handle_command(
        self: &Arc<Self>,
        command: Command,
        context: Option<TargetContext>,
        events: mpsc::UnboundedSender<MachineEvent>,
    ) -> Response {
        match command {
            Command::Start {
                command_id,
                session_id,
                account_id,
                workspace_root,
                source_path,
                cwd,
                command,
                deadline_ms,
            } => {
                self.handle_start(
                    command_id,
                    session_id,
                    account_id,
                    workspace_root,
                    source_path,
                    cwd,
                    command,
                    deadline_ms,
                    context,
                    events,
                )
                .await
            }
            Command::Read {
                command_id,
                offset,
                max_bytes,
                wait_ms,
            } => {
                self.handle_read(&command_id, offset, max_bytes, wait_ms)
                    .await
            }
            Command::WatchProgress {
                command_id,
                session_id,
            } => self.watch_progress(command_id, session_id, events),
            Command::Stop { command_id, reason } => {
                self.handle_stop(&command_id, &reason, &events).await
            }
            Command::StopScope { scope, reason } => {
                self.handle_stop_scope(&scope, &reason, &events).await
            }
            Command::Reconcile {
                expected_ids,
                include_all_manifests,
            } => {
                self.handle_reconcile(&expected_ids, include_all_manifests)
                    .await
            }
            Command::Purge { command_id } => self.handle_purge(&command_id).await,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_start(
        self: &Arc<Self>,
        command_id: String,
        session_id: String,
        account_id: String,
        workspace_root: String,
        source_path: Option<String>,
        cwd: Option<String>,
        command: String,
        deadline_ms: i64,
        context: Option<TargetContext>,
        events: mpsc::UnboundedSender<MachineEvent>,
    ) -> Response {
        if !valid_command_id(&command_id) {
            return refused("invalid_command_id", "invalid background command id");
        }
        let cap = self.capability();
        if !cap.ready {
            return refused(
                "background_commands_unavailable",
                cap.detail
                    .as_deref()
                    .unwrap_or("background command self-probe not ready"),
            );
        }
        let Some(ctx) = context else {
            return refused(
                "workspace_unavailable",
                "missing Target Machine workspace context",
            );
        };
        let view = match ctx.view {
            Ok(view) => view,
            Err(reason) => return refused("isolation_unavailable", &reason),
        };
        let verified = match validate::validate_workspace_and_cwd(
            &self.config.state_dir,
            ctx.bound_workspace,
            &ctx.registered_workspaces,
            &ctx.worktree_roots,
            &workspace_root,
            source_path.as_deref(),
            cwd.as_deref(),
        ) {
            Ok(v) => v,
            Err(err) => {
                let msg = format!("{err:#}");
                let code = if msg.contains("invalid_cwd") {
                    "invalid_cwd"
                } else {
                    "workspace_mismatch"
                };
                return refused(code, &msg);
            }
        };

        let lock = self.id_lock(&command_id);
        let _guard = lock.lock().await;
        let now = unix_ms();

        // Atomic TOCTOU-free claim via staged temp + renameat2(RENAME_NOREPLACE).
        match self.store.try_claim(&command_id, ClaimKind::Started, now) {
            Ok(Ok(())) => {}
            Ok(Err(existing)) => match existing.kind {
                ClaimKind::Tombstone => {
                    return refused(
                        "tombstoned",
                        "command_id was tombstoned by prior reconciliation",
                    );
                }
                ClaimKind::Started => {
                    if let Ok(Some(manifest)) = self.store.read_manifest(&command_id) {
                        return Response::Started {
                            command_id,
                            started_at_ms: manifest.started_at_ms,
                            deadline_ms: manifest.deadline_ms,
                        };
                    }
                    return refused("duplicate_command_id", "command_id already claimed");
                }
            },
            Err(err) => return refused("storage_error", &format!("{err:#}")),
        }

        // Reserve a Machine-wide capacity slot atomically under one mutex before
        // launching so concurrent Starts with distinct IDs cannot exceed the cap.
        if !self.try_reserve_slot(&command_id) {
            observe(
                self.store.purge(&command_id, now),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "purge",
            );
            return refused(
                "machine_capacity",
                "Machine concurrent background-command cap reached",
            );
        }

        let response = self
            .launch_claimed_command(
                command_id.clone(),
                session_id,
                account_id,
                verified,
                command,
                deadline_ms,
                now,
                ctx.storage_environment,
                view,
                events,
            )
            .await;
        if !matches!(response, Response::Started { .. }) {
            self.release_reserved_slot(&command_id);
        }
        response
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch_claimed_command(
        self: &Arc<Self>,
        command_id: String,
        session_id: String,
        account_id: String,
        verified: validate::VerifiedWorkspace,
        command: String,
        deadline_ms: i64,
        now: i64,
        storage_environment: std::collections::BTreeMap<String, String>,
        view: Option<SessionView>,
        events: mpsc::UnboundedSender<MachineEvent>,
    ) -> Response {
        let env = match validate::build_environment(
            &self.config.extra_environment,
            storage_environment,
        ) {
            Ok(env) => env,
            Err(err) => return refused("environment_error", &format!("{err:#}")),
        };

        let (shell, argv_override) = match shell_in(view, &verified.cwd, &command) {
            Ok(started) => started,
            Err(err) => return refused("isolation_unavailable", &format!("{err:#}")),
        };
        let paths = self.store.output_path(&command_id);
        let paths = paths.and_then(|output| Ok((output, self.store.result_path(&command_id)?)));
        let (output_path, result_path) = match paths {
            Ok(paths) => paths,
            Err(err) => return refused("storage_error", &format!("{err:#}")),
        };
        let spec = RunnerSpecV1 {
            schema: SCHEMA_VERSION,
            command_id: command_id.clone(),
            session_id: session_id.clone(),
            account_id: account_id.clone(),
            workspace_root: verified.workspace_root,
            source_path: verified.source_path,
            cwd: verified.cwd,
            shell,
            command,
            environment: env,
            deadline_ms,
            state_dir: self.config.state_dir.clone(),
            machine_tmpdir: self.config.machine_tmpdir.clone(),
            gate_slots_dir: self.config.gate_slots_dir.clone(),
            external_sockets: self.config.external_sockets.clone(),
            output_path,
            result_path,
            test_cgroup_root: None,
            extra_ro_mounts: Vec::new(),
            argv_override,
            lease_file: None,
        };
        let spec_path = match self.store.write_spec(&spec) {
            Ok(p) => p,
            Err(err) => return refused("storage_error", &format!("{err:#}")),
        };
        let unit = unit_name(self.store.namespace_tag(), &command_id);
        let verified_path = match self.store.verified_path(&command_id) {
            Ok(p) => p,
            Err(err) => return refused("storage_error", &format!("{err:#}")),
        };
        let manifest = ManifestV1 {
            schema: SCHEMA_VERSION,
            command_id: command_id.clone(),
            session_id: session_id.clone(),
            account_id: account_id.clone(),
            unit_name: unit.clone(),
            created_at_ms: now,
            started_at_ms: now,
            deadline_ms,
            terminal: None,
            output_evicted: false,
        };
        if let Err(err) = self.store.write_manifest(&manifest) {
            return refused("storage_error", &format!("{err:#}"));
        }

        if let Err(err) = systemd::start_unit(&self.config.runner_binary, &unit, &spec_path).await {
            let failed_report = TerminalReport {
                command_id: command_id.clone(),
                session_id,
                status: TerminalStatus::Failed,
                exit_code: None,
                reason: Some(sanitize_str(&format!("{err:#}"))),
                cleanup_confirmed: true,
                output_tail: String::new(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: unix_ms(),
            };
            let mut failed_manifest = manifest;
            failed_manifest.terminal = Some(failed_report);
            observe(
                self.store.write_manifest(&failed_manifest),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "manifest",
            );
            return refused("spawn_failed", &format!("{err:#}"));
        }

        // Wait (bounded) for the runner's pre-exec containment verification gate
        // before acknowledging `Response::Started`.
        if let Err((code, message)) = self
            .await_pre_exec_verification(&command_id, &unit, &verified_path)
            .await
        {
            let _ = systemd::stop_unit(&unit).await;
            let failed_report = TerminalReport {
                command_id: command_id.clone(),
                session_id,
                status: TerminalStatus::Failed,
                exit_code: None,
                reason: Some(sanitize_str(&message)),
                cleanup_confirmed: true,
                output_tail: String::new(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: unix_ms(),
            };
            let mut failed_manifest = manifest;
            failed_manifest.terminal = Some(failed_report);
            observe(
                self.store.write_manifest(&failed_manifest),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "manifest",
            );
            return refused(code, &message);
        }

        let notify = Arc::new(Notify::new());
        self.promote_slot_to_live(
            command_id.clone(),
            LiveJob {
                session_id,
                account_id,
                terminal_notify: Arc::clone(&notify),
                progress_until: None,
            },
        );
        self.spawn_unit_watcher(command_id.clone(), unit, notify, events);

        Response::Started {
            command_id,
            started_at_ms: now,
            deadline_ms,
        }
    }

    async fn await_pre_exec_verification(
        &self,
        command_id: &str,
        unit: &str,
        verified_path: &std::path::Path,
    ) -> std::result::Result<(), (&'static str, String)> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(4_500);
        loop {
            if let Ok(marker) = std::fs::read_to_string(verified_path) {
                let marker = marker.trim();
                if marker == "ok" {
                    return Ok(());
                }
                let detail = marker.strip_prefix("err:").unwrap_or(marker).to_owned();
                return Err(("containment_verification_failed", detail));
            }
            if let Ok(Some(res)) = self.store.read_runner_result(command_id) {
                // Runner always writes `results/<id>.verified = "ok"` strictly
                // before releasing PID 1. Re-check the marker: any result file
                // without an `"ok"` marker means pre-exec containment setup failed.
                if let Ok(marker) = std::fs::read_to_string(verified_path)
                    && marker.trim() == "ok"
                {
                    return Ok(());
                }
                return Err((
                    "containment_verification_failed",
                    res.reason.unwrap_or_else(|| {
                        "background runner exited before passing containment verification".into()
                    }),
                ));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err((
                    "containment_verification_failed",
                    "timed out waiting for runner pre-exec containment verification".to_owned(),
                ));
            }
            if matches!(
                systemd::query_unit_state(unit).await,
                Ok(UnitState::Inactive | UnitState::FailedOom | UnitState::FailedOther)
            ) && !verified_path.exists()
                && !matches!(self.store.read_runner_result(command_id), Ok(Some(_)))
            {
                return Err((
                    "containment_verification_failed",
                    "background runner exited before passing containment verification".to_owned(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn spawn_unit_watcher(
        self: &Arc<Self>,
        command_id: String,
        unit: String,
        notify: Arc<Notify>,
        events: mpsc::UnboundedSender<MachineEvent>,
    ) {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                if let Ok(Some(res)) = manager.store.read_runner_result(&command_id) {
                    let report = res.into_report();
                    manager.finish_live(&command_id, report, &events).await;
                    notify.notify_waiters();
                    return;
                }
                match systemd::query_unit_state(&unit).await {
                    Ok(UnitState::Active) => {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    Ok(state) => {
                        // Give runner a brief moment to finish atomic result rename.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let report = if let Ok(Some(res)) =
                            manager.store.read_runner_result(&command_id)
                        {
                            res.into_report()
                        } else {
                            let reason = match state {
                                UnitState::FailedOom => "oom_killed",
                                _ => "unit_exited",
                            };
                            let session_id = manager
                                .live
                                .lock()
                                .jobs
                                .get(&command_id)
                                .map(|j| j.session_id.clone())
                                .unwrap_or_default();
                            TerminalReport {
                                command_id: command_id.clone(),
                                session_id,
                                status: TerminalStatus::Interrupted,
                                exit_code: None,
                                reason: Some(reason.to_owned()),
                                cleanup_confirmed: true,
                                output_tail: manager
                                    .store
                                    .read_output_slice(&command_id, 0, storage::REPORT_TAIL_BYTES)
                                    .map(|(s, _)| s)
                                    .unwrap_or_default(),
                                output_total_bytes: 0,
                                output_truncated: false,
                                finished_at_ms: unix_ms(),
                            }
                        };
                        manager.finish_live(&command_id, report, &events).await;
                        notify.notify_waiters();
                        return;
                    }
                    Err(error) => {
                        observe::<()>(
                            Err(error),
                            SignalCode::CowboyBackgroundCommandPersistenceFailed,
                            "poll_terminal",
                        );
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
            }
        });
    }

    async fn recheck_terminal_cleanup(&self, manifest: &mut ManifestV1) -> bool {
        let Some(term) = manifest.terminal.as_ref() else {
            return false;
        };
        if term.cleanup_confirmed {
            return true;
        }
        if systemd::verify_unit_cleaned(&manifest.unit_name).await {
            if let Some(term) = manifest.terminal.as_mut() {
                term.cleanup_confirmed = true;
            }
            observe(
                self.store.write_manifest(manifest),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "manifest",
            );
            return true;
        }
        false
    }

    async fn finish_live(
        &self,
        command_id: &str,
        report: TerminalReport,
        events: &mpsc::UnboundedSender<MachineEvent>,
    ) {
        let lock = self.id_lock(command_id);
        let _guard = lock.lock().await;
        self.live.lock().jobs.remove(command_id);
        let mut final_report = report;
        if let Ok(Some(mut manifest)) = observed(
            self.store.read_manifest(command_id),
            SignalCode::CowboyBackgroundCommandPersistenceFailed,
            "read_manifest",
        ) {
            if manifest.terminal.is_some() {
                return;
            }
            manifest.terminal = Some(final_report.clone());
            if !final_report.cleanup_confirmed {
                let _ = self.recheck_terminal_cleanup(&mut manifest).await;
                if let Some(updated) = manifest.terminal.clone() {
                    final_report = updated;
                }
            }
            observe(
                self.store.write_manifest(&manifest),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "manifest",
            );
        }
        self.emit_event_or(
            events,
            MachineEvent::BackgroundCommandTerminal {
                report: Box::new(final_report),
            },
        );
        observe(
            self.store.gc(unix_ms()),
            SignalCode::CowboyBackgroundCommandPersistenceFailed,
            "gc",
        );
    }

    async fn handle_read(
        &self,
        command_id: &str,
        offset: u64,
        max_bytes: usize,
        wait_ms: u64,
    ) -> Response {
        if !valid_command_id(command_id) {
            return refused("invalid_command_id", "invalid background command id");
        }
        let max_bytes = max_bytes.clamp(1, MAX_READ_BYTES);
        let wait_ms = wait_ms.min(MAX_READ_WAIT_MS);

        if wait_ms > 0 {
            let notify = self
                .live
                .lock()
                .jobs
                .get(command_id)
                .map(|j| Arc::clone(&j.terminal_notify));
            if let Some(notify) = notify {
                let _ =
                    tokio::time::timeout(Duration::from_millis(wait_ms), notify.notified()).await;
            }
        }

        let running = self.live.lock().jobs.contains_key(command_id);
        let manifest = match self.store.read_manifest(command_id) {
            Ok(Some(m)) => m,
            Ok(None) => return refused("not_found", "background command not found"),
            Err(err) => return refused("storage_error", &format!("{err:#}")),
        };
        let (output, len, next_offset) = self
            .store
            .read_output_slice_cursor(command_id, offset, max_bytes)
            .unwrap_or_else(|_| (String::new(), 0, offset));
        let truncated = manifest
            .terminal
            .as_ref()
            .is_some_and(|t| t.output_truncated);
        Response::Read {
            command_id: command_id.to_owned(),
            running,
            terminal: manifest.terminal.map(Box::new),
            output,
            offset,
            total_bytes: len,
            next_offset: Some(next_offset),
            truncated,
        }
    }

    async fn handle_stop(
        &self,
        command_id: &str,
        reason: &str,
        events: &mpsc::UnboundedSender<MachineEvent>,
    ) -> Response {
        if !valid_command_id(command_id) {
            return refused("invalid_command_id", "invalid background command id");
        }
        let lock = self.id_lock(command_id);
        let _guard = lock.lock().await;
        let Ok(Some(mut manifest)) = self.store.read_manifest(command_id) else {
            return Response::Stopped {
                command_id: command_id.to_owned(),
                cleanup_confirmed: true,
                terminal: None,
            };
        };
        if manifest.terminal.is_some() {
            let mut confirmed = self.recheck_terminal_cleanup(&mut manifest).await;
            if !confirmed {
                let stopped = systemd::stop_unit(&manifest.unit_name)
                    .await
                    .unwrap_or(false);
                if stopped && systemd::verify_unit_cleaned(&manifest.unit_name).await {
                    if let Some(term) = manifest.terminal.as_mut() {
                        term.cleanup_confirmed = true;
                    }
                    observe(
                        self.store.write_manifest(&manifest),
                        SignalCode::CowboyBackgroundCommandPersistenceFailed,
                        "manifest",
                    );
                    confirmed = true;
                }
            }
            let term = manifest.terminal.expect("checked is_some above");
            return Response::Stopped {
                command_id: command_id.to_owned(),
                cleanup_confirmed: confirmed,
                terminal: Some(Box::new(term)),
            };
        }
        let confirmed = systemd::stop_unit(&manifest.unit_name)
            .await
            .unwrap_or(false);
        if !confirmed {
            return Response::Stopped {
                command_id: command_id.to_owned(),
                cleanup_confirmed: false,
                terminal: None,
            };
        }
        self.live.lock().jobs.remove(command_id);
        let mut report = if let Ok(Some(res)) = self.store.read_runner_result(command_id) {
            res.into_report()
        } else {
            TerminalReport {
                command_id: command_id.to_owned(),
                session_id: manifest.session_id.clone(),
                status: TerminalStatus::Stopped,
                exit_code: None,
                reason: Some(sanitize_str(reason)),
                cleanup_confirmed: true,
                output_tail: self
                    .store
                    .read_output_slice(command_id, 0, storage::REPORT_TAIL_BYTES)
                    .map(|(s, _)| s)
                    .unwrap_or_default(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: unix_ms(),
            }
        };
        report.cleanup_confirmed = true;
        manifest.terminal = Some(report.clone());
        observe(
            self.store.write_manifest(&manifest),
            SignalCode::CowboyBackgroundCommandPersistenceFailed,
            "manifest",
        );
        self.emit_event_or(
            events,
            MachineEvent::BackgroundCommandTerminal {
                report: Box::new(report.clone()),
            },
        );
        Response::Stopped {
            command_id: command_id.to_owned(),
            cleanup_confirmed: true,
            terminal: Some(Box::new(report)),
        }
    }

    async fn handle_stop_scope(
        &self,
        scope: &Scope,
        reason: &str,
        events: &mpsc::UnboundedSender<MachineEvent>,
    ) -> Response {
        let mut target_ids = Vec::new();
        for (id, job) in self.live.lock().jobs.iter() {
            let matches = match scope {
                Scope::Session(s) => job.session_id == *s,
                Scope::Account(a) => !a.is_empty() && job.account_id == *a,
            };
            if matches {
                target_ids.push(id.clone());
            }
        }
        // Also scan non-terminal and unconfirmed-cleanup manifests on disk.
        if let Ok(ids) = self.store.list_manifest_ids() {
            for id in ids {
                if target_ids.contains(&id) {
                    continue;
                }
                if let Ok(Some(m)) = self.store.read_manifest(&id)
                    && (m.terminal.is_none()
                        || m.terminal.as_ref().is_some_and(|t| !t.cleanup_confirmed))
                {
                    let matches = match scope {
                        Scope::Session(s) => m.session_id == *s,
                        Scope::Account(a) => !a.is_empty() && m.account_id == *a,
                    };
                    if matches {
                        target_ids.push(id);
                    }
                }
            }
        }
        let mut stopped_ids = Vec::new();
        let mut all_confirmed = true;
        for id in target_ids {
            match self.handle_stop(&id, reason, events).await {
                Response::Stopped {
                    command_id,
                    cleanup_confirmed,
                    ..
                } => {
                    if cleanup_confirmed {
                        stopped_ids.push(command_id);
                    } else {
                        all_confirmed = false;
                    }
                }
                _ => all_confirmed = false,
            }
        }
        Response::ScopeStopped {
            stopped_ids,
            all_confirmed,
        }
    }

    async fn handle_reconcile(
        &self,
        expected_ids: &[String],
        include_all_manifests: bool,
    ) -> Response {
        let now = unix_ms();
        let mut entries = Vec::with_capacity(expected_ids.len());
        for id in expected_ids {
            if !valid_command_id(id) {
                continue;
            }
            let lock = self.id_lock(id);
            let _guard = lock.lock().await;
            if let Some(entry) = self.reconcile_entry_for(id).await {
                entries.push(entry);
                continue;
            }
            // No active job or manifest: atomically tombstone via renameat2(RENAME_NOREPLACE).
            match self.store.try_claim(id, ClaimKind::Tombstone, now) {
                Ok(Ok(())) => entries.push(ReconcileEntry::NotFoundTombstoned {
                    command_id: id.clone(),
                }),
                Ok(Err(existing)) => match existing.kind {
                    ClaimKind::Tombstone => entries.push(ReconcileEntry::NotFoundTombstoned {
                        command_id: id.clone(),
                    }),
                    ClaimKind::Started => {
                        if let Some(entry) = self.reconcile_entry_for(id).await {
                            entries.push(entry);
                        } else {
                            entries.push(ReconcileEntry::NotFoundTombstoned {
                                command_id: id.clone(),
                            });
                        }
                    }
                },
                Err(error) => observe::<()>(
                    Err(error),
                    SignalCode::CowboyBackgroundCommandPersistenceFailed,
                    "reconcile_claim",
                ),
            }
        }
        let mut all_manifests = Vec::new();
        if include_all_manifests && let Ok(ids) = self.store.list_manifest_ids() {
            for id in ids {
                if let Some(entry) = self.reconcile_entry_for(&id).await {
                    all_manifests.push(entry);
                }
            }
        }
        Response::Reconciled {
            entries,
            all_manifests,
        }
    }

    async fn reconcile_entry_for(&self, id: &str) -> Option<ReconcileEntry> {
        if let Ok(Some(mut manifest)) = observed(
            self.store.read_manifest(id),
            SignalCode::CowboyBackgroundCommandPersistenceFailed,
            "reconcile_read_manifest",
        ) {
            if manifest.terminal.is_some() {
                let _ = self.recheck_terminal_cleanup(&mut manifest).await;
                let term = manifest.terminal.expect("checked is_some above");
                return Some(ReconcileEntry::Terminal(Box::new(term)));
            }
            if let Ok(Some(res)) = self.store.read_runner_result(id) {
                let report = res.into_report();
                manifest.terminal = Some(report);
                let _ = self.recheck_terminal_cleanup(&mut manifest).await;
                observe(
                    self.store.write_manifest(&manifest),
                    SignalCode::CowboyBackgroundCommandPersistenceFailed,
                    "manifest",
                );
                let term = manifest.terminal.expect("set above");
                return Some(ReconcileEntry::Terminal(Box::new(term)));
            }
            let output_bytes = self
                .store
                .output_path(id)
                .ok()
                .and_then(|p| std::fs::metadata(p).ok())
                .map_or(0, |m| m.len());
            return Some(ReconcileEntry::Running {
                command_id: id.to_owned(),
                session_id: manifest.session_id,
                started_at_ms: manifest.started_at_ms,
                deadline_ms: manifest.deadline_ms,
                output_total_bytes: output_bytes,
            });
        }
        None
    }

    async fn handle_purge(&self, command_id: &str) -> Response {
        if !valid_command_id(command_id) {
            return refused("invalid_command_id", "invalid background command id");
        }
        let lock = self.id_lock(command_id);
        let _guard = lock.lock().await;
        {
            let live = self.live.lock();
            if live.jobs.contains_key(command_id) || live.reserved.contains(command_id) {
                return refused("command_still_running", "cannot purge a running command");
            }
        }
        if let Err(err) = self.store.purge(command_id, unix_ms()) {
            return refused("storage_error", &format!("{err:#}"));
        }
        Response::Purged {
            command_id: command_id.to_owned(),
        }
    }
}

fn refused(code: &str, message: &str) -> Response {
    Response::Refused {
        code: code.to_owned(),
        message: sanitize_str(message),
    }
}
