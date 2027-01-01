//! Stable Machine-local broker for detached ACP workers.
//!
//! The broker deliberately contains no Cowboy business state and no ACP parsing.
//! It grants one controller lease, routes commands, starts session workers, and
//! lets workers replay their unacknowledged outboxes after either side restarts.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::os::fd::{AsFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(test)]
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result, ensure};
use parking_lot::Mutex;
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use crate::runtime_wire::{
    CoreCommand, Frame, MIN_PROTOCOL_VERSION, PeerRole, RuntimeEvent, StartSession, WorkerCommand,
    WorkerSnapshot, WorkerState, read_frame,
};
#[cfg(test)]
use crate::runtime_wire::{PROTOCOL_VERSION, write_frame};

mod account_unit;
mod account_worker;
mod admission;
mod automation_worker;
pub(crate) use mcp_launch::{ManagedResumeProbe, probe_worker_capability};
mod cleanups;
mod core_overflow;
mod core_queue;
mod deleted_session_cleanup;
mod direct_era;
mod runtime_cleanup;
mod session_agents;
mod session_replay;
pub(crate) use runtime_cleanup::execution_namespace_root;
mod crashed_drain;
pub mod deletions;
mod hibernation;
mod host_ipv4_only;
pub use host_ipv4_only::{DEFAULT_HOST_IPV4_ONLY_SYSTEMCTL, HostIpv4OnlyEgressConfig};
mod auth_generation_pins;
mod heartbeat_sweep;
mod incarnations;
pub mod liveness;
mod liveness_counters;
pub(crate) mod mcp_launch;
mod namespace;
mod pauses;
mod post_edit;
mod provider_roll;
mod readmission;
mod recycle;
mod systemd_exit;
mod task_controls;
mod worker_environment;
mod worker_launch;
pub(crate) mod wrap_up;

/// Consecutive failed cleanup attempts (about three minutes of backoff) after
/// which a nominated Session stops holding its handles in this process.
const CLEANUP_ATTEMPT_LIMIT: usize = 8;
const WORKER_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(45);
const WORKER_MONITOR_INTERVAL: Duration = Duration::from_secs(15);
const CORE_COMMAND_QUEUE_CAPACITY: usize = 64;
const TRANSIENT_UNIT_COLLECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A worker that just closed its socket is usually still exiting (flushing
/// its logs and marking its writer stopped); stopping its unit at once killed
/// every rolled worker mid-flush. A real orphan is stopped after this grace.
const ORPHAN_EXIT_GRACE: Duration = Duration::from_secs(3);
const DIRECT_WORKER_GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(3);
const DIRECT_WORKER_TERM_TIMEOUT: Duration = Duration::from_secs(2);
const DIRECT_WORKER_KILL_TIMEOUT: Duration = Duration::from_secs(1);
const DIRECT_WORKER_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Longest a worker start waits for a live Provider installation that fences
/// its Plugin; an upgrade normally resolves in about a minute.
const PROVIDER_INSTALL_LAUNCH_WAIT: Duration = Duration::from_secs(300);
use admission::{LAUNCH_ADMISSION_WAIT, LAUNCH_REFUSED_FOR_MEMORY, LAUNCH_SLOTS, LaunchAdmission};
const PROVIDER_INSTALL_LAUNCH_POLL: Duration = Duration::from_millis(250);

fn worker_generation_failure_allows_fallback(error: &anyhow::Error) -> bool {
    let detail = format!("{error:#}");
    // Auth, missing native threads, and restore timeouts are session-local.
    // Retrying a previous worker generation hydrates the same thread and hides the real
    // failure behind "fallback after generation launch failed".
    !error.is::<worker_launch::DirectLaunchContended>()
        && !crate::machine_plugins::MachinePluginStore::portable_launch_credentials_changed(error)
        && !error
            .downcast_ref::<systemd_exit::GateRefusal>()
            .is_some_and(|refusal| !refusal.settled())
        && !crate::provider_behavior::is_provider_auth_required_error(&detail)
        && !crate::provider_behavior::is_native_session_restore_timeout(&detail)
        // Anthropic refused the account, not this worker. Another start would
        // ask it again.
        && crate::claude_refusal::classify(&detail).is_none()
        // Older workers do not attach the ACP method to this diagnostic. A
        // missing ACP resource cannot be repaired by selecting an older
        // worker, which may not even understand the exact Provider package.
        && !detail.contains("acp connection: Resource not found:")
        // Memory is the Device's, not the generation's.
        && !detail.contains(LAUNCH_REFUSED_FOR_MEMORY)
        && !detail.contains(crate::provider_account::PROVIDER_CUSTODY_REMOVED)
        && !detail.contains("account_busy")
        && !detail.contains("containment_unavailable")
        && !detail.contains("account admission")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnMode {
    /// Child process mode for macOS, development, and hermetic tests. Linux
    /// production uses user-systemd so workers survive broker restarts.
    Direct,
    SystemdUser,
}

fn direct_worker_is_current(
    workers: &Mutex<HashMap<String, u32>>,
    session_id: &str,
    pid: u32,
) -> bool {
    workers.lock().get(session_id).copied() == Some(pid)
}

async fn wait_for_direct_worker_exit(
    workers: &Mutex<HashMap<String, u32>>,
    session_id: &str,
    pid: u32,
    timeout: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !direct_worker_is_current(workers, session_id, pid) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(DIRECT_WORKER_EXIT_POLL_INTERVAL).await;
    }
}

fn signal_direct_worker(
    workers: &Mutex<HashMap<String, u32>>,
    session_id: &str,
    pid: u32,
    signal: rustix::process::Signal,
) -> Result<()> {
    // Keep the original mapping borrowed through the syscall. No subprocess,
    // PATH lookup or await may separate this owner check from signal delivery.
    let workers = workers.lock();
    if workers.get(session_id).copied() != Some(pid) {
        return Ok(());
    }
    let group = crate::plugin_process::owned_group_id(pid).context("invalid owned worker group")?;
    match rustix::process::kill_process_group(group, signal) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("signalling direct worker {session_id} group {pid}"))
        }
    }
}

fn direct_worker_group_exists(pid: u32) -> bool {
    let Some(group) = crate::plugin_process::owned_group_id(pid) else {
        return true; // Invalid ownership is not evidence of process absence.
    };
    observed_group_exists(rustix::process::test_kill_process_group(group), pid)
}

fn observed_group_exists(result: rustix::io::Result<()>, pid: u32) -> bool {
    match result {
        Ok(()) => true,
        Err(rustix::io::Errno::SRCH) => false,
        Err(error) => {
            // EPERM proves no absence. An external kill program's exit status
            // used to conflate it with ESRCH and could release this fence early.
            tracing::error!(pid, %error, "probing direct worker process group failed");
            true
        }
    }
}

async fn wait_for_direct_worker_group_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !direct_worker_group_exists(pid) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(DIRECT_WORKER_EXIT_POLL_INTERVAL).await;
    }
}

async fn reap_direct_worker_group(
    workers: &Mutex<HashMap<String, u32>>,
    session_id: &str,
    pid: u32,
) -> bool {
    if !direct_worker_group_exists(pid) {
        return true;
    }
    tracing::warn!(session = %session_id, pid, "direct worker exited with live process-group descendants; sending TERM");
    if let Err(error) =
        signal_direct_worker(workers, session_id, pid, rustix::process::Signal::TERM)
    {
        tracing::warn!(session = %session_id, pid, %error, "direct worker descendant TERM failed");
    }
    if wait_for_direct_worker_group_exit(pid, DIRECT_WORKER_TERM_TIMEOUT).await {
        return true;
    }
    tracing::error!(session = %session_id, pid, "direct worker descendants ignored TERM; sending KILL");
    if let Err(error) =
        signal_direct_worker(workers, session_id, pid, rustix::process::Signal::KILL)
    {
        tracing::error!(session = %session_id, pid, %error, "direct worker descendant KILL failed");
    }
    let reaped = wait_for_direct_worker_group_exit(pid, DIRECT_WORKER_KILL_TIMEOUT).await;
    if !reaped {
        tracing::error!(session = %session_id, pid, "direct worker process group survived KILL timeout");
    }
    reaped
}

async fn enforce_direct_worker_exit(
    workers: Arc<Mutex<HashMap<String, u32>>>,
    session_id: String,
    pid: u32,
    graceful_timeout: Duration,
    term_timeout: Duration,
    kill_timeout: Duration,
) -> bool {
    if wait_for_direct_worker_exit(&workers, &session_id, pid, graceful_timeout).await {
        return true;
    }
    tracing::warn!(session = %session_id, pid, "direct worker ignored graceful Stop; sending TERM");
    if let Err(error) =
        signal_direct_worker(&workers, &session_id, pid, rustix::process::Signal::TERM)
    {
        tracing::warn!(session = %session_id, pid, %error, "direct worker TERM failed");
    }
    if wait_for_direct_worker_exit(&workers, &session_id, pid, term_timeout).await {
        return true;
    }
    tracing::error!(session = %session_id, pid, "direct worker ignored TERM; sending KILL");
    if let Err(error) =
        signal_direct_worker(&workers, &session_id, pid, rustix::process::Signal::KILL)
    {
        tracing::error!(session = %session_id, pid, %error, "direct worker KILL failed");
    }
    wait_for_direct_worker_exit(&workers, &session_id, pid, kill_timeout).await
}

pub type WorkspaceSnapshotFn =
    Arc<dyn Fn() -> Vec<crate::machine_protocol::MachineWorkspace> + Send + Sync>;

#[derive(Clone)]
pub struct MachineBrokerArgs {
    /// Stable endpoint advertised to workers and the controller.
    pub socket: PathBuf,
    pub worker_command: PathBuf,
    pub desired_generation: String,
    pub spawn_mode: SpawnMode,
    /// Environment owned by the Machine component resolver and injected into
    /// every worker.
    pub worker_environment: BTreeMap<String, String>,
    /// Content-addressed Provider generations and Service-auth projections used
    /// to build each session's process environment.
    pub provider_store: Arc<crate::machine_plugins::MachinePluginStore>,
    /// Roots containing Machine-owned session worktrees. Permanent session
    /// deletion may reclaim marked Cargo targets below these exact boundaries.
    pub worktree_root: crate::session_workspace::WorktreeRoots,
    /// Live registry, required for in-place colocated launch admission.
    pub configured_workspaces: Option<WorkspaceSnapshotFn>,
    pub worker_ready_timeout: Duration,
    /// Machine state directory whose `calls/sessions` holds managed-call
    /// contexts and `extensions/sessions` session-extension descriptors.
    /// Local parent workers receive their stable context path.
    pub call_context_root: Option<PathBuf>,
    /// Gives sessions memory on a Machine without a local backend.
    pub memory_relay: Option<Arc<crate::memory_relay::MemoryRelay>>,
    /// Explicit host-operator opt-in declaring that PID 1 enforces
    /// `IPAddressDeny=::/0` (with only loopback/ULA IPv6 exceptions) on
    /// `user-<uid>.slice`. Validated live before omitting `RestrictAddressFamilies=`
    /// on colocated `direct-native` workers; defaults to `None` (always unit seccomp).
    pub host_ipv4_only_egress: Option<HostIpv4OnlyEgressConfig>,
}

#[derive(Clone)]
struct Controller {
    lease: u64,
    tx: mpsc::UnboundedSender<Frame>,
    protocol: u16,
    outer_machine_protocol: Option<u16>,
}

#[derive(Clone)]
struct WorkerPeer {
    /// Verified launch identity, not a field reported by the worker.
    agent_no: Option<u32>,
    connection_id: u64,
    epoch: String,
    tx: mpsc::UnboundedSender<Frame>,
    snapshot: WorkerSnapshot,
    /// Highest event sequence a Controller consumed (its ACK, relayed here).
    /// `snapshot.last_runtime_seq` also counts events emitted while no
    /// Controller was attached, which no Controller has seen.
    acked_runtime_seq: u64,
    earliest_unacked_seq: Option<u64>,
    highest_runtime_seq: u64,
    /// Only live while this peer's hibernation reservation is held.
    hibernating: std::sync::Weak<AtomicU64>,
    replay_gate: Option<(u64, u64)>,
    welcomed: bool,
    replay_deferred: bool,
    last_seen: Instant,
    /// Duplicate broker fd used only to measure unread delivered worker frames.
    receive_probe: Option<Arc<OwnedFd>>,
    liveness: Option<Arc<liveness::Connection>>,
    negotiated_protocol: u16,
    raw_wrap_up_steering: bool,
    hint_tx: Option<mpsc::Sender<Frame>>,
    diag_reply_tx: Option<mpsc::Sender<Frame>>,
    last_hinted_target: Option<crate::runtime_wire::DeliveryTarget>,
    crashed_drain_fenced: bool,
    floor_confined: bool,
    host_cgroup_confined: bool,
    floor_binding: Option<(String, String)>,
    peer_pid: Option<u32>,
    /// Highest `runtime_seq` reflected in `snapshot.pending_prompt_count` so
    /// replayed `TurnStarted` / `UndeliveredPrompt` events cannot double-subtract
    /// and out-of-order snapshots cannot regress the inventory count (R5-M8).
    pending_prompt_watermark_seq: u64,
    /// Validated terminal `(runtime_seq, state, exit_detail)` established by a
    /// streamed `RuntimeEvent::Status`, preserved across subsequent snapshots
    /// and disconnect for the matching worker epoch (R5-M9).
    validated_terminal_detail: Option<(u64, WorkerState, String)>,
}

struct WorkerRegistration {
    session_id: String,
    epoch: String,
    generation: String,
    executable: Option<String>,
    fallback_for: Option<String>,
    connection_id: u64,
    tx: mpsc::UnboundedSender<Frame>,
}

#[derive(Clone)]
struct DeletedWorkspace {
    workspace: crate::session_workspace::CleanupWorkspace,
    command_id: String,
}

/// A read-only, content-free view of the broker's durable state for diagnostics.
/// It holds the broker weakly, so it never keeps one alive, and is empty until a
/// broker attaches. Counts and flags only; see `crate::durable_state`.
#[derive(Clone, Default)]
pub struct DurableStateView(Arc<Mutex<Option<std::sync::Weak<Broker>>>>);

impl DurableStateView {
    fn attach(&self, broker: &Arc<Broker>) {
        *self.0.lock() = Some(Arc::downgrade(broker));
    }

    /// `None` until a broker is attached (or after it ended). Each dataset is
    /// read separately, so this is not an atomic snapshot across datasets.
    pub fn status(&self) -> Option<crate::durable_state::DurableState> {
        let broker = self.0.lock().as_ref()?.upgrade()?;
        Some(broker.durable_state())
    }

    /// `sha256:<hex>` Provider generations, per Provider, that resident
    /// Sessions on this Machine were launched with: every registered launch
    /// declaration (a worker generation cutover relaunches each of them on
    /// its exact Provider generation) and every live worker's self-reported
    /// launch. Generation retention keeps them whatever the Controller pins.
    /// `None` until a broker is attached (or after it ended).
    pub fn resident_provider_generations(&self) -> Option<BTreeMap<String, BTreeSet<String>>> {
        let broker = self.0.lock().as_ref()?.upgrade()?;
        Some(broker.resident_provider_generations())
    }

    /// Credential generations resident Sessions launched with for this exact
    /// account, including native donor homes. `None` without an attached broker.
    pub fn resident_provider_auth_generations(
        &self,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Option<BTreeMap<String, BTreeSet<u64>>> {
        let broker = self.0.lock().as_ref()?.upgrade()?;
        Some(broker.resident_provider_auth_generations(account))
    }
}

/// How often a queued rollout replacement checks whether someone is waiting.
const CUTOVER_PRIORITY_POLL: Duration = Duration::from_millis(100);

/// Half the CPUs, between 2 and 8: native Provider startup is CPU-bound.
struct Broker {
    browsers: Option<Arc<crate::machine_browser::BrowserManager>>,
    args: MachineBrokerArgs,
    /// Rollout replacements (generation cutovers and Provider rolls) start at
    /// most this many native runtimes at once: a credential rotation used to
    /// relaunch every idle Claude worker together, and 28 concurrent native
    /// starts on 6 vCPUs took 16 s each instead of 3 s.
    cutover_launches: Arc<tokio::sync::Semaphore>,
    controller: Mutex<Option<Controller>>,
    workers: Mutex<HashMap<String, WorkerPeer>>,
    /// A leaf lock.
    session_replays: Mutex<session_replay::Replays>,
    pending_commands: Mutex<HashMap<String, VecDeque<WorkerCommand>>>,
    trace_spans: Mutex<crate::runtime_trace::MachineSpans>,
    sessions: Mutex<HashMap<String, StartSession>>,
    session_states: Mutex<HashMap<String, WorkerState>>,
    /// Last startup detail emitted by a worker before readiness. Generation
    /// fallback decisions use this to distinguish session-scoped failures from
    /// a bad Cowboy worker rollout.
    startup_failures: Mutex<HashMap<String, String>>,
    /// Exit detail retained across disconnect when a worker explicitly reached
    /// `WorkerState::Exited` before closing its socket (e.g. clean recycle).
    terminal_exits: Mutex<HashMap<String, String>>,
    launching: Mutex<HashSet<String>>,
    preconnect_rolls: Mutex<HashSet<String>>,
    awaiting_reconnect: Mutex<HashSet<String>>,
    cancelled_sessions: Arc<Mutex<HashSet<String>>>,
    /// Tombstoned by a reset whose old worker stop is unconfirmed, with whether
    /// the next reset's declaration has arrived (`recycle`). A leaf lock.
    reset_fenced_sessions: Mutex<HashMap<String, bool>>,
    /// Adopt-only replacement declarations rejected at ingress or admission,
    /// storing their monotonic `EnsureSession` ingress sequence (`recycle`).
    /// Kept separate from `reset_fenced_sessions` so unrelated rollouts proceed.
    rejected_adopt_declarations: Mutex<HashMap<String, u64>>,
    /// Staged replacement declarations from `adopt_only` `EnsureSession` frames
    /// awaiting their correlated `StopSession("reset-...")` (`recycle`; R3-H6).
    staged_reset_declarations: Mutex<HashMap<String, recycle::StagedResetDeclaration>>,
    /// Bounded idempotent outcome cache for `reset-` stop command IDs bound to
    /// their incumbent worker epoch (`recycle`; R3-H7).
    completed_reset_outcomes: Mutex<recycle::CompletedResetOutcomes>,
    ensure_ingress_seq: AtomicU64,
    permanently_deleted_sessions: Mutex<HashSet<String>>,
    dispatched_prompts: Mutex<wrap_up::DispatchedPrompts>,
    running_commands: core_queue::Running,
    pending_core_commands: Mutex<HashMap<String, usize>>,
    /// Account stops must not be undone by ordinary reset or hibernation.
    /// Cache only; the auth store retains stop intent across resident restarts.
    account_quiesced_sessions: Mutex<HashSet<String>>,
    deletion_journal: Mutex<Option<deletions::Journal>>,
    /// Advisory nominations of deleted Sessions' original worktree roots, so a
    /// resident restart can finish artifact cleanup. Present only on a Machine
    /// admitted to write the deletion journal.
    cleanup_continuations: Mutex<Option<cleanups::Store>>,
    /// Test-only record of cache-protection revocations that were attempted.
    #[cfg(test)]
    revoked_cache_protection: Mutex<Vec<(String, &'static str)>>,
    /// In-process attempts before a Session with a durable nomination stops
    /// retrying, and the first backoff delay. Giving up releases its retained
    /// handles; the nomination retries after the next Machine restart.
    cleanup_retry: Mutex<(usize, Duration)>,
    /// Validated durable Session incarnation namespace. Writes are refused unless
    /// the dedicated writer build was admitted by the component owner.
    incarnations: Mutex<Option<incarnations::Store>>,
    /// Session workspaces awaiting generated-artifact cleanup after their
    /// process owner has been stopped and collected. Source worktrees and
    /// branches are retained.
    deleted_session_workspaces: Mutex<HashMap<String, DeletedWorkspace>>,
    runtime_cleanup: Option<runtime_cleanup::RuntimeCleanup>,
    /// Serializes launch declarations, deletion, reset and artifact cleanup per session.
    /// Cleanup may hold a gate across filesystem I/O so a replacement cannot
    /// start midway without blocking unrelated sessions.
    session_lifecycle_gates: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// In-flight explicit context resets, keyed by their controller command id.
    /// A permanent stop removes the token so a late reset task cannot revive a
    /// session that was genuinely deleted while the old worker was stopping.
    resetting_sessions: Mutex<HashMap<String, String>>,
    departing_cleanup: Arc<Mutex<HashMap<String, wrap_up::DepartingCleanup>>>,
    read_stops: crate::managed_calls::host::ReadStops,
    post_edit: Arc<post_edit::PostEditState>,
    crashed_drains: crashed_drain::State,
    replacing: Mutex<HashMap<String, String>>,
    serialized_cutovers: Mutex<HashMap<String, crate::account_admission::Lease>>,
    /// Session-local rollback pins. A healthy fallback must remain available
    /// even though the global desired generation is still marked unhealthy.
    fallback_pins: Mutex<HashMap<String, String>>,
    fallback_targets: Mutex<HashMap<String, String>>,
    /// Sessions whose candidate launch marked a provider generation unhealthy.
    /// Tracking the source lets deletion retract only its own failure.
    unhealthy_generations: Mutex<HashMap<(String, String), HashSet<String>>>,
    healthy_generations: Mutex<HashSet<(String, String)>>,
    /// Exact direct-mode worker owners. A bounded stop watchdog uses this map
    /// on macOS where per-session systemd units are unavailable. Entries are
    /// removed only by the task that reaps the matching child PID.
    direct_worker_pids: Arc<Mutex<HashMap<String, u32>>>,
    /// Socket custody, the predecessor-era fence and adopted exit settlement.
    direct_eras: direct_era::DirectEras,
    /// Independent from the leader PID: failure or task abortion retains this
    /// fence until the owned cgroup's empty observation has been confirmed.
    direct_worker_trees: Arc<Mutex<HashSet<String>>>,
    desired_generation: Mutex<String>,
    previous_generation: Mutex<Option<String>>,
    generation_commands: Mutex<HashMap<String, PathBuf>>,
    #[cfg(test)]
    deleted_session_owner_collected: AtomicBool,
    next_connection: AtomicU64,
    liveness: liveness::Hub,
    pauses: pauses::Pauses,
    next_lease: AtomicU64,
}

impl Broker {
    fn new(args: MachineBrokerArgs) -> Self {
        let mut generation_commands = HashMap::new();
        if !args.desired_generation.is_empty() {
            generation_commands
                .insert(args.desired_generation.clone(), args.worker_command.clone());
        }
        Self {
            desired_generation: Mutex::new(args.desired_generation.clone()),
            cutover_launches: Arc::new(tokio::sync::Semaphore::new(
                account_unit::cutover_concurrency(),
            )),
            args,
            browsers: None,
            controller: Mutex::new(None),
            workers: Mutex::new(HashMap::new()),
            session_replays: Mutex::default(),
            pending_commands: Mutex::new(HashMap::new()),
            trace_spans: Mutex::default(),
            sessions: Mutex::new(HashMap::new()),
            session_states: Mutex::new(HashMap::new()),
            startup_failures: Mutex::new(HashMap::new()),
            terminal_exits: Mutex::new(HashMap::new()),
            launching: Mutex::new(HashSet::new()),
            preconnect_rolls: Mutex::new(HashSet::new()),
            awaiting_reconnect: Mutex::new(HashSet::new()),
            cancelled_sessions: Arc::default(),
            reset_fenced_sessions: Mutex::new(HashMap::new()),
            rejected_adopt_declarations: Mutex::new(HashMap::new()),
            staged_reset_declarations: Mutex::new(HashMap::new()),
            completed_reset_outcomes: Mutex::new(recycle::CompletedResetOutcomes::default()),
            ensure_ingress_seq: AtomicU64::new(1),
            permanently_deleted_sessions: Mutex::new(HashSet::new()),
            dispatched_prompts: Mutex::new(wrap_up::DispatchedPrompts::default()),
            running_commands: core_queue::Running::default(),
            pending_core_commands: Mutex::new(HashMap::new()),
            account_quiesced_sessions: Mutex::new(HashSet::new()),
            deletion_journal: Mutex::new(None),
            cleanup_continuations: Mutex::new(None),
            #[cfg(test)]
            revoked_cache_protection: Mutex::new(Vec::new()),
            cleanup_retry: Mutex::new((CLEANUP_ATTEMPT_LIMIT, Duration::from_secs(1))),
            incarnations: Mutex::new(None),
            deleted_session_workspaces: Mutex::new(HashMap::new()),
            runtime_cleanup: None,
            session_lifecycle_gates: Mutex::new(HashMap::new()),
            resetting_sessions: Mutex::new(HashMap::new()),
            departing_cleanup: Arc::new(Mutex::new(HashMap::new())),
            read_stops: Default::default(),
            post_edit: Arc::new(post_edit::PostEditState::default()),
            crashed_drains: crashed_drain::State::default(),
            replacing: Mutex::new(HashMap::new()),
            serialized_cutovers: Mutex::default(),
            fallback_pins: Mutex::new(HashMap::new()),
            fallback_targets: Mutex::new(HashMap::new()),
            unhealthy_generations: Mutex::new(HashMap::new()),
            healthy_generations: Mutex::new(HashSet::new()),
            direct_worker_pids: Arc::new(Mutex::new(HashMap::new())),
            direct_eras: direct_era::DirectEras::default(),
            direct_worker_trees: Arc::new(Mutex::new(HashSet::new())),
            previous_generation: Mutex::new(None),
            generation_commands: Mutex::new(generation_commands),
            #[cfg(test)]
            deleted_session_owner_collected: AtomicBool::new(false),
            next_connection: AtomicU64::new(1),
            liveness: liveness::Hub::default(),
            pauses: pauses::Pauses::default(),
            next_lease: AtomicU64::new(1),
        }
    }

    fn snapshots(&self) -> Vec<WorkerSnapshot> {
        let pending_prompts: HashMap<String, u64> = self
            .pending_commands
            .lock()
            .iter()
            .map(|(session_id, commands)| {
                let count = commands
                    .iter()
                    .filter(|command| matches!(command, WorkerCommand::Prompt { .. }))
                    .count();
                (session_id.clone(), u64::try_from(count).unwrap_or(u64::MAX))
            })
            .collect();
        let sessions = self.sessions.lock().clone();
        let states = self.session_states.lock().clone();
        let failures = self.startup_failures.lock().clone();
        let terminal_exits = self.terminal_exits.lock().clone();
        let commands = self.generation_commands.lock().clone();
        let mut snapshots = self.collect_live_worker_snapshots(&sessions, &pending_prompts);
        let live: HashSet<String> = snapshots
            .iter()
            .map(|snapshot| snapshot.session_id.clone())
            .collect();
        for (session_id, session) in sessions {
            if live.contains(&session_id) {
                continue;
            }
            let state = states
                .get(&session_id)
                .copied()
                .unwrap_or(WorkerState::Starting);
            let exit_detail =
                Self::dormant_exit_detail(state, &session_id, &failures, &terminal_exits);
            snapshots.push(WorkerSnapshot {
                agent_no: session.agent_no,
                session_id: session_id.clone(),
                worker_epoch: format!("broker-{session_id}"),
                generation: session.generation.clone(),
                executable: commands
                    .get(&session.generation)
                    .map(|path| path.display().to_string()),
                launch: Some(session.clone()),
                state,
                agent_session_id: session.agent_session_id,
                native_thread_materialized: None,
                current_turn_id: None,
                supports_current_turn: false,
                delivery_controls: crate::runtime_wire::DeliveryControls::default(),
                btw: None,
                wrap_up_steering: false,
                supports_subagent_cancel: false,
                last_runtime_seq: 0,
                pending_permissions: Vec::new(),
                config_options: None,
                context_used: None,
                context_size: None,
                pending_prompt_count: pending_prompts.get(&session_id).copied().unwrap_or(0),
                drain_requested: false,
                exit_detail,
                background_tasks: None,
                reports_worker_pins: false,
                worker_pinned_background_tasks: None,
                native_cycle_id: None,
                native_cycle_active: false,
                incarnation: None,
                account_unit: None,
                uncertain_effect: self.retained_receiptless_uncertain(&session_id),
                crashed_drain_active: false,
            });
        }
        for snapshot in &mut snapshots {
            snapshot.incarnation = self.reported_lineage(&snapshot.session_id);
        }
        snapshots.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        snapshots
    }

    fn attach_controller_with_outer(
        &self,
        protocol: u16,
        outer_machine_protocol: Option<u16>,
        tx: &mpsc::UnboundedSender<Frame>,
        post_edit: Option<(bool, mpsc::Sender<post_edit::QueuedControllerPostEdit>)>,
    ) -> u64 {
        let lease = self.next_lease.fetch_add(1, Ordering::Relaxed);
        let welcome = self.sanitized_snapshots(outer_machine_protocol, protocol);
        let _ = tx.send(Frame::Welcome {
            protocol,
            controller_epoch: lease,
            workers: welcome.clone(),
        });
        // Atomically install primary/diagnostic leases and enqueue reconciled
        // catch-up snapshots (with `crashed_drain_active`) + drain retirements
        // BEFORE arming worker replay so no replayed event can overtake an
        // active drain marker (R10-H6).
        let orphaned = post_edit::install_controller_and_arm_replays(
            self,
            Controller {
                lease,
                tx: tx.clone(),
                protocol,
                outer_machine_protocol,
            },
            post_edit,
            &welcome,
        );
        post_edit::notify_orphaned(orphaned);
        self.replay_pending_crashed_drains_for_new_controller(lease);
        self.replay_custody_notices(tx, outer_machine_protocol);
        lease
    }

    #[cfg(test)]
    fn install_controller(&self, tx: mpsc::UnboundedSender<Frame>) -> u64 {
        let lease = self.next_lease.fetch_add(1, Ordering::Relaxed);
        self.controller.lock().replace(Controller {
            lease,
            tx,
            protocol: PROTOCOL_VERSION,
            outer_machine_protocol: Some(crate::machine_protocol::MACHINE_PROTOCOL_VERSION),
        });
        lease
    }

    fn pin_fallback(&self, session_id: &str, worker_generation: &str, failed_generation: &str) {
        self.fallback_pins
            .lock()
            .insert(session_id.to_owned(), worker_generation.to_owned());
        self.fallback_targets
            .lock()
            .insert(session_id.to_owned(), failed_generation.to_owned());
    }

    fn unpin_fallback(&self, session_id: &str) {
        self.fallback_pins.lock().remove(session_id);
        self.fallback_targets.lock().remove(session_id);
    }

    fn clear_generation_failures_for_session(&self, session_id: &str) {
        self.unhealthy_generations.lock().retain(|_, sessions| {
            sessions.remove(session_id);
            !sessions.is_empty()
        });
    }

    fn quarantine_generation_if_unproven(
        &self,
        generation: &str,
        provider: &str,
        session_id: &str,
    ) {
        let generation_key = (generation.to_owned(), provider.to_owned());
        let healthy_generations = self.healthy_generations.lock();
        if healthy_generations.contains(&generation_key) {
            return;
        }
        self.unhealthy_generations
            .lock()
            .entry(generation_key)
            .or_default()
            .insert(session_id.to_owned());
        drop(healthy_generations);
    }

    fn rehabilitate_generation(&self, generation: &str, provider: &str) -> Vec<String> {
        let generation_key = (generation.to_owned(), provider.to_owned());
        let mut healthy_generations = self.healthy_generations.lock();
        let mut unhealthy_generations = self.unhealthy_generations.lock();
        healthy_generations.insert(generation_key.clone());
        unhealthy_generations.remove(&generation_key);
        drop(unhealthy_generations);
        drop(healthy_generations);
        let sessions = self.sessions.lock();
        let rehabilitated: Vec<String> = self
            .fallback_targets
            .lock()
            .iter()
            .filter(|(session_id, failed_generation)| {
                *failed_generation == generation
                    && sessions
                        .get(*session_id)
                        .is_some_and(|session| session.provider == provider)
            })
            .map(|(session_id, _)| session_id.clone())
            .collect();
        drop(sessions);
        for session_id in &rehabilitated {
            self.unpin_fallback(session_id);
        }
        let draining: Vec<String> = {
            let mut workers = self.workers.lock();
            rehabilitated
                .iter()
                .filter_map(|session_id| {
                    let worker = workers.get_mut(session_id)?;
                    if worker.snapshot.generation == generation {
                        return None;
                    }
                    worker.snapshot.drain_requested = true;
                    Some(session_id.clone())
                })
                .collect()
        };
        for session_id in draining {
            self.route_worker(&session_id, WorkerCommand::Drain);
        }
        rehabilitated
    }

    fn controller_for(&self, lease: u64) -> Option<mpsc::UnboundedSender<Frame>> {
        self.controller
            .lock()
            .as_ref()
            .filter(|controller| controller.lease == lease)
            .map(|controller| controller.tx.clone())
    }

    #[cfg(test)]
    fn current_controller(&self) -> Option<mpsc::UnboundedSender<Frame>> {
        self.controller
            .lock()
            .as_ref()
            .map(|controller| controller.tx.clone())
    }

    fn remove_controller(&self, lease: u64) {
        let orphaned = {
            let mut controller = self.controller.lock();
            if controller
                .as_ref()
                .is_some_and(|current| current.lease == lease)
            {
                self.retire_controller_pending_prompts();
                controller.take();
            }
            self.post_edit.remove_controller_collect(lease)
        };
        post_edit::notify_orphaned(orphaned);
    }

    fn route_worker(&self, session_id: &str, command: WorkerCommand) {
        let is_drain = matches!(command, WorkerCommand::Drain);
        let terminal_stop = matches!(&command, WorkerCommand::Stop { .. });
        if terminal_stop || matches!(command, WorkerCommand::Cancel { .. }) {
            self.read_stops.cancel(session_id);
        }
        match self
            .workers
            .lock()
            .get(session_id)
            .map(|worker| worker.tx.clone())
        {
            Some(tx) => {
                let _ = tx.send(Frame::WorkerCommand {
                    session_id: session_id.to_owned(),
                    command: self.trace_worker_dispatch(session_id, command),
                });
            }
            _ => {
                self.queue_pending(session_id, command);
            }
        }
        if terminal_stop {
            self.arm_direct_worker_stop(session_id);
        }
        if is_drain
            && (self.rollout_cutover_unavailable(session_id)
                || self
                    .workers
                    .lock()
                    .get(session_id)
                    .is_some_and(|w| w.snapshot.state == WorkerState::Crashed))
        {
            self.flush_pending(session_id);
        }
    }

    fn arm_direct_worker_stop(&self, session_id: &str) {
        if self.args.spawn_mode != SpawnMode::Direct {
            return;
        }
        let pid = self.direct_worker_pids.lock().get(session_id).copied();
        if let Some(pid) = pid {
            self.arm_direct_worker_stop_pid(session_id, pid);
        }
    }

    fn arm_direct_worker_stop_pid(&self, session_id: &str, pid: u32) {
        if self.args.spawn_mode != SpawnMode::Direct {
            return;
        }
        let workers = Arc::clone(&self.direct_worker_pids);
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            if !enforce_direct_worker_exit(
                workers,
                session_id.clone(),
                pid,
                DIRECT_WORKER_GRACEFUL_STOP_TIMEOUT,
                DIRECT_WORKER_TERM_TIMEOUT,
                DIRECT_WORKER_KILL_TIMEOUT,
            )
            .await
            {
                tracing::error!(session = %session_id, pid, "direct worker remained owned after KILL timeout");
            }
        });
    }

    /// Permanent deletion must not depend on the worker honouring Stop. A
    /// systemd worker whose ACP loop never completes otherwise stays alive and
    /// attached until its next broker reconnect is rejected, possibly hours
    /// later. Direct workers have the equivalent PID watchdog above.
    fn arm_deleted_worker_unit_stop(self: &Arc<Self>, session_id: &str) {
        if self.args.spawn_mode != SpawnMode::SystemdUser {
            return;
        }
        let broker = Arc::clone(self);
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(
                DIRECT_WORKER_GRACEFUL_STOP_TIMEOUT
                    + DIRECT_WORKER_TERM_TIMEOUT
                    + DIRECT_WORKER_KILL_TIMEOUT,
            )
            .await;
            if !broker.cancelled_sessions.lock().contains(&session_id) {
                return;
            }
            let unit = worker_unit_name(&broker.args.socket, &session_id);
            let active = Command::new("systemctl")
                .args(["--user", "is-active", "--quiet", &unit])
                .status();
            match tokio::time::timeout(Duration::from_secs(10), active).await {
                Ok(Ok(status)) if status.success() => {}
                _ => return,
            }
            tracing::warn!(session = %session_id, "deleted session worker ignored Stop; stopping its unit");
            let stop = Command::new("systemctl")
                .args(["--user", "stop", &unit])
                .status();
            match tokio::time::timeout(Duration::from_secs(10), stop).await {
                Ok(Ok(status)) if status.success() => {}
                Ok(Ok(status)) => {
                    tracing::warn!(session = %session_id, %status, "stopping deleted worker unit failed")
                }
                Ok(Err(error)) => {
                    tracing::warn!(session = %session_id, %error, "stopping deleted worker unit failed")
                }
                Err(_) => {
                    tracing::warn!(session = %session_id, "stopping deleted worker unit timed out")
                }
            }
        });
    }

    /// New prompts wait behind a generation handoff. Cancellation and
    /// permission replies still route to the old worker because they are part
    /// of the in-flight turn that must reach its safe boundary.
    #[cfg(test)]
    fn route_prompt(&self, session_id: &str, command: WorkerCommand) {
        self.route_prompt_guarded(session_id, command);
    }

    fn queue_pending(&self, session_id: &str, command: WorkerCommand) {
        let command_id = worker_command_id(&command);
        let mut pending = self.pending_commands.lock();
        let queue = pending.entry(session_id.to_owned()).or_default();
        if command_id.is_some_and(|command_id| {
            queue
                .iter()
                .any(|queued| worker_command_id(queued) == Some(command_id))
        }) {
            return;
        }
        queue.push_back(command);
    }

    fn trace_worker_dispatch(&self, session_id: &str, mut command: WorkerCommand) -> WorkerCommand {
        if let WorkerCommand::Prompt {
            command_id,
            trace: Some(trace),
            ..
        } = &mut command
        {
            self.trace_spans
                .lock()
                .dispatch(session_id, command_id, trace);
        }
        command
    }

    fn worker_matches(&self, session_id: &str, connection_id: u64, epoch: &str) -> bool {
        self.workers
            .lock()
            .get(session_id)
            .is_some_and(|worker| worker.connection_id == connection_id && worker.epoch == epoch)
    }

    fn remove_worker(&self, session_id: &str, connection_id: u64) -> Option<WorkerPeer> {
        let mut workers = self.workers.lock();
        self.post_edit.remove_worker(session_id, connection_id);
        if workers
            .get(session_id)
            .is_some_and(|worker| worker.connection_id == connection_id)
        {
            self.read_stops.cancel(session_id);
            return workers.remove(session_id);
        }
        None
    }

    fn attach_worker_receive_probe(
        &self,
        session_id: &str,
        connection_id: u64,
        socket: std::os::fd::BorrowedFd<'_>,
        observed: Option<Arc<liveness::Connection>>,
    ) {
        let probe = socket
            .try_clone_to_owned()
            .inspect_err(|error| {
                tracing::warn!(session = session_id, %error, "worker receive-queue probe unavailable");
            })
            .ok();
        if let Some(worker) = self.workers.lock().get_mut(session_id)
            && worker.connection_id == connection_id
        {
            if let Some(probe) = probe {
                worker.receive_probe = Some(Arc::new(probe));
            }
            worker.liveness = observed;
        }
    }

    fn update_snapshot(&self, mut snapshot: WorkerSnapshot, connection_id: u64) -> bool {
        let session_id = snapshot.session_id.clone();
        if self.check_deletion_journal().is_err() {
            return false;
        }
        // Authenticate the original peer before a rejected snapshot can send
        // anything to the current worker. A replaced peer owns no such effect.
        if !self.worker_matches(&session_id, connection_id, &snapshot.worker_epoch) {
            return false;
        }
        let Some(agent_no) =
            self.worker_agent_no(&session_id, connection_id, &snapshot.worker_epoch)
        else {
            return false;
        };
        snapshot.agent_no = agent_no;
        if let Some(launch) = snapshot.launch.as_mut() {
            launch.agent_no = agent_no;
            if !self.verify_reported_launch(launch) {
                return false;
            }
        }
        let binding = self.verify_floor_snapshot(&snapshot, connection_id);
        let state;
        let launch = snapshot.launch.clone();
        // Keep declaration validation and replacement in one critical section.
        // In particular, an old worker cannot undo a staged workspace reset.
        // Deletion takes the same cancelled -> sessions lock order.
        let cancelled = self.cancelled_sessions.lock();
        let mut sessions = self.sessions.lock();
        if self.snapshot_donor_binding_invalid(&session_id, launch.as_ref())
            || launch
                .as_ref()
                .is_some_and(worker_launch::invalid_execution_binding)
            || launch
                .as_ref()
                .is_some_and(|launch| launch.session_id != session_id)
            || sessions.get(&session_id).is_some_and(|declared| {
                !worker_launch::snapshot_matches_declaration(declared, launch.as_ref())
            })
            || self
                .workers
                .lock()
                .get(&session_id)
                .and_then(|worker| worker.snapshot.launch.as_ref())
                .is_some_and(|previous| {
                    !worker_launch::snapshot_matches_retained_launch(previous, launch.as_ref())
                })
        {
            if let Some(worker) = self.workers.lock().get(&session_id)
                && worker.connection_id == connection_id
                && worker.epoch == snapshot.worker_epoch
            {
                let _ = worker.tx.send(Frame::Reject {
                    reason: "worker session placement differs from the session declaration".into(),
                });
            }
            return false;
        }
        let first_launch;
        if let Some(worker) = self.workers.lock().get_mut(&session_id)
            && worker.connection_id == connection_id
            && worker.epoch == snapshot.worker_epoch
        {
            snapshot.reports_worker_pins = worker.snapshot.reports_worker_pins;
            snapshot.drain_requested |= worker.snapshot.drain_requested;
            snapshot.crashed_drain_active = false;
            Self::reconcile_worker_snapshot_fields(worker, &mut snapshot);
            state = snapshot.state;
            if let Some(retained) = worker.snapshot.uncertain_effect.clone() {
                crate::runtime_wire::merge_uncertain_effect(
                    &mut snapshot.uncertain_effect,
                    retained,
                );
            }
            if let Some(session_retained) = self.retained_receiptless_uncertain(&session_id) {
                crate::runtime_wire::merge_uncertain_effect(
                    &mut snapshot.uncertain_effect,
                    session_retained,
                );
            }
            if let Some(effect) = snapshot.uncertain_effect.clone()
                && !self
                    .permanently_deleted_sessions
                    .lock()
                    .contains(&session_id)
            {
                self.record_session_uncertain_effect(&session_id, effect);
            }
            worker.raw_wrap_up_steering = snapshot.wrap_up_steering;
            if worker.floor_binding.is_none() {
                worker.floor_binding = binding;
            }
            first_launch = Self::awaiting_launch(worker) && snapshot.launch.is_some();
            worker.snapshot = snapshot;
            worker.last_seen = Instant::now();
        } else {
            return false;
        }
        if cancelled.contains(&session_id) {
            return false;
        }
        if let Some(launch) = launch.as_ref()
            && let Some(failed_generation) = launch.fallback_for.as_ref()
        {
            self.awaiting_reconnect.lock().remove(&session_id);
            let desired = self.desired_generation.lock().clone();
            let generation_is_healthy = self
                .healthy_generations
                .lock()
                .contains(&(failed_generation.clone(), launch.provider.clone()));
            if (desired.is_empty() || desired == *failed_generation) && !generation_is_healthy {
                self.pin_fallback(&session_id, &launch.generation, failed_generation);
                *self.previous_generation.lock() = Some(launch.generation.clone());
                self.unhealthy_generations
                    .lock()
                    .entry((failed_generation.clone(), launch.provider.clone()))
                    .or_default()
                    .insert(session_id.clone());
            }
        }
        if let Some(mut launch) = launch {
            // Worker reports can reconstruct launch placement, but their old
            // startup preferences cannot configure a future replacement.
            launch.initial_config_preferences = None;
            mcp_launch::declare(&mut sessions, &mut launch, true);
        }
        drop(sessions);
        self.session_states.lock().insert(session_id.clone(), state);
        drop(cancelled);
        // Welcome can precede first launch; register lease & flush after releasing locks.
        if first_launch {
            self.observe_worker_floor_after_launch(&session_id);
            self.flush_pending(&session_id);
        }
        true
    }

    fn touch_worker(&self, session_id: &str, connection_id: u64) {
        if let Some(worker) = self.workers.lock().get_mut(session_id)
            && worker.connection_id == connection_id
        {
            worker.last_seen = Instant::now();
        }
    }

    fn acknowledge_worker_event(
        &self,
        session_id: &str,
        connection_id: u64,
        worker_epoch: String,
        runtime_seq: u64,
    ) {
        let tx = self
            .workers
            .lock()
            .get_mut(session_id)
            .filter(|worker| worker.connection_id == connection_id && worker.epoch == worker_epoch)
            .map(|worker| {
                worker.acked_runtime_seq = worker.acked_runtime_seq.max(runtime_seq);
                if worker.acked_runtime_seq >= worker.highest_runtime_seq {
                    worker.earliest_unacked_seq = None;
                } else if worker
                    .earliest_unacked_seq
                    .is_some_and(|first| first <= worker.acked_runtime_seq)
                {
                    worker.earliest_unacked_seq = Some(worker.acked_runtime_seq.saturating_add(1));
                }
                worker.tx.clone()
            });
        if let Some(tx) = tx {
            let _ = tx.send(Frame::Ack {
                session_id: session_id.to_owned(),
                worker_epoch,
                runtime_seq,
            });
        }
    }

    #[cfg(test)]
    fn register_worker(&self, registration: WorkerRegistration) -> Result<()> {
        self.register_worker_inner(registration, true, None, false)
    }

    fn register_worker_inner(
        &self,
        registration: WorkerRegistration,
        welcomed: bool,
        resumed_drain: Option<(String, crashed_drain::RetiredLaunch)>,
        reports_worker_pins: bool,
    ) -> Result<()> {
        self.check_deletion_journal()?;
        let current_number = self
            .registration_agent_key(&registration.session_id, &registration.epoch)?
            .agent_no();
        self.admit_worker_registration(&registration.session_id)?;
        let mut named_account = None;
        if let Some(exit) = self
            .args
            .provider_store
            .account_worker_exit_current(&registration.session_id)?
        {
            ensure!(
                !exit.tree_exited,
                "account worker has no live launch reservation"
            );
            named_account = Some(exit.account);
        }
        if named_account.is_none() {
            named_account = self
                .sessions
                .lock()
                .get(&registration.session_id)
                .map(|launch| launch.provider_account_id.clone())
                .filter(|account| !account.is_default());
        }
        ensure!(
            !self.account_session_stopped(&registration.session_id),
            "account session is quiesced"
        );
        let WorkerRegistration {
            session_id,
            epoch,
            generation,
            executable,
            fallback_for,
            connection_id,
            tx,
        } = registration;
        if self.cancelled_sessions.lock().contains(&session_id) {
            // `handle_peer` turns this error into the only legal pre-Welcome
            // response: Reject. Sending Stop first makes the worker treat the
            // handshake as malformed and retry a permanently deleted session.
            anyhow::bail!("session {session_id} was deleted");
        }
        self.awaiting_reconnect.lock().remove(&session_id);
        self.terminal_exits.lock().remove(&session_id);
        let desired = self.desired_generation.lock().clone();
        let fallback_provider = self
            .sessions
            .lock()
            .get(&session_id)
            .map(|session| session.provider.clone());
        let fallback_is_healthy = fallback_for.as_ref().is_some_and(|failed| {
            fallback_provider.as_ref().is_some_and(|provider| {
                self.healthy_generations
                    .lock()
                    .contains(&(failed.clone(), provider.clone()))
            })
        });
        if fallback_for
            .as_ref()
            .is_some_and(|failed| desired.is_empty() || failed == &desired)
            && !fallback_is_healthy
        {
            self.pin_fallback(
                &session_id,
                &generation,
                fallback_for.as_deref().expect("checked above"),
            );
            *self.previous_generation.lock() = Some(generation.clone());
        }
        if let Some(executable) = executable.as_ref() {
            let mut commands = self.generation_commands.lock();
            if generation != desired || !commands.contains_key(&generation) {
                commands.insert(generation.clone(), PathBuf::from(executable));
            }
        }
        let agent_no = (current_number != 1).then_some(current_number);
        let mut workers = self.workers.lock();
        if let Some(account) = &named_account {
            self.args
                .provider_store
                .ensure_no_native_purge_active(account)?;
        }
        if resumed_drain.is_some() && self.launching.lock().contains(&session_id) {
            anyhow::bail!("session {session_id} launch is already in progress");
        }
        if let Some(existing) = workers.get(&session_id)
            && existing.epoch != epoch
        {
            anyhow::bail!(
                "session {session_id} already has worker epoch {}",
                existing.epoch
            );
        }
        let drain_requested = self.registration_drain_requested(&session_id, &generation);
        let replaced = workers.insert(
            session_id.clone(),
            account_unit::new_registered_peer(
                &session_id,
                &epoch,
                &generation,
                executable,
                connection_id,
                tx,
                welcomed,
                drain_requested,
            ),
        );
        let peer = workers.get_mut(&session_id).expect("just inserted");
        peer.agent_no = agent_no;
        peer.snapshot.agent_no = agent_no;
        let (replaced_same_epoch_pid, restored_state) = Self::apply_same_epoch_reconnect(
            replaced.as_ref(),
            &epoch,
            workers.get_mut(&session_id).expect("just inserted"),
        );
        workers
            .get_mut(&session_id)
            .expect("just inserted")
            .snapshot
            .reports_worker_pins = reports_worker_pins;
        let orphaned_crashed_drains = self.rebind_crashed_drain_on_reconnect(
            &session_id,
            &epoch,
            connection_id,
            replaced_same_epoch_pid,
            resumed_drain,
            workers.get_mut(&session_id).expect("just inserted"),
        );
        if let Some(old) = replaced {
            self.post_edit.remove_worker(&session_id, old.connection_id);
        }
        drop(workers);
        self.finish_worker_registration(session_id, orphaned_crashed_drains, restored_state);
        Ok(())
    }

    fn flush_pending(&self, session_id: &str) {
        self.flush_pending_guarded(session_id);
    }

    /// The Session's durable lineage, reported only while this build's writer
    /// is admitted. A reader-only build could miss a rotation made by a writer
    /// elsewhere, so it reports none rather than a value nobody maintains.
    fn reported_lineage(&self, session_id: &str) -> Option<String> {
        let store = self.incarnations.lock();
        let store = store.as_ref().filter(|store| store.writer_enabled())?;
        store.get(session_id).map(|entry| entry.incarnation.clone())
    }

    fn send_controller(&self, frame: Frame) {
        let controller = self
            .controller
            .lock()
            .as_ref()
            .map(|c| (c.tx.clone(), c.protocol, c.outer_machine_protocol));
        let Some((tx, protocol, outer)) = controller else {
            return;
        };
        self.send_sanitized_to_controller(&tx, protocol, outer, frame);
    }

    fn send_sanitized_to_controller(
        &self,
        tx: &mpsc::UnboundedSender<Frame>,
        protocol: u16,
        outer: Option<u16>,
        mut frame: Frame,
    ) {
        if matches!(frame, Frame::BtwEvent { .. })
            && protocol < crate::runtime_wire::BTW_PROTOCOL_VERSION
        {
            return;
        }
        if matches!(frame, Frame::ProviderCustodyRemoved { .. })
            && !Self::supports_custody_notices(outer)
        {
            return;
        }
        if let Frame::CommandAck { busy, .. } = &mut frame
            && outer.is_some_and(|v| {
                v < crate::machine_protocol::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION
            })
        {
            *busy = None;
        }
        if let Frame::Snapshot { mut worker } = frame {
            wrap_up::backfill_departing_launch(self, &mut worker);
            worker.incarnation = self.reported_lineage(&worker.session_id);
            self.sanitize_snapshot_for_controller_protocols(&mut worker, outer, protocol);
            self.send_snapshot_ordered_with_crashed_drain(tx, worker, outer);
            return;
        }
        if let Frame::WorkerEvent {
            session_id, event, ..
        } = &mut frame
        {
            if protocol < crate::runtime_wire::SUBAGENT_OBSERVATION_PROTOCOL_VERSION {
                crate::runtime_wire::retire_observation(event);
            }
            if let RuntimeEvent::Update { update, .. } = event
                && crate::runtime_wire::current_turn_support(update).is_some()
            {
                let (raw, wproto) = self.workers.lock().get(session_id).map_or((false, 0), |p| {
                    (p.raw_wrap_up_steering, p.negotiated_protocol)
                });
                let declared = self
                    .sessions
                    .lock()
                    .get(session_id)
                    .map(|s| s.provider.clone());
                wrap_up::sanitize_capability_event(
                    update,
                    raw,
                    wproto,
                    outer,
                    protocol,
                    declared.as_deref(),
                );
            }
        }
        let _ = tx.send(frame);
    }

    fn publish_session_state(&self, session_id: &str, state: WorkerState) {
        if state != WorkerState::Exited {
            self.terminal_exits.lock().remove(session_id);
        }
        self.session_states
            .lock()
            .insert(session_id.to_owned(), state);
        if let Some(worker) = self
            .snapshots()
            .into_iter()
            .find(|worker| worker.session_id == session_id)
        {
            self.send_controller(Frame::Snapshot {
                worker: Box::new(worker),
            });
        }
    }

    fn command_rejected(&self, session_id: &str, command_id: String, reason: String) {
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id: session_id.to_owned(),
            command_id,
            accepted: false,
            reason: Some(reason),
        });
    }

    fn session_lifecycle_gate(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        self.session_lifecycle_gates
            .lock()
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn attach_deletion_journal(&self, journal: deletions::Journal) {
        self.cancelled_sessions
            .lock()
            .extend(journal.deleted().iter().cloned());
        self.permanently_deleted_sessions
            .lock()
            .extend(journal.deleted().iter().cloned());
        *self.deletion_journal.lock() = Some(journal);
    }

    fn check_deletion_journal(&self) -> Result<()> {
        if let Some(journal) = self.deletion_journal.lock().as_ref() {
            journal.check()?;
        }
        Ok(())
    }

    async fn record_deletion(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let broker = Arc::clone(self);
        let session_id = session_id.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Some(journal) = broker.deletion_journal.lock().as_mut() {
                journal.check()?;
                // Acquire both tombstone locks BEFORE committing `mark_deleted`
                // so no concurrent abort handler can observe a committed journal
                // or publish a live snapshot after durable deletion (R15-M1).
                let mut cancelled = broker.cancelled_sessions.lock();
                let mut deleted = broker.permanently_deleted_sessions.lock();
                if journal.writer_enabled() {
                    journal.mark_deleted(&session_id)?;
                }
                cancelled.insert(session_id.clone());
                deleted.insert(session_id.clone());
            }
            Ok(())
        })
        .await
        .context("joining Session deletion journal write")?
    }

    fn attach_cleanup_continuations(&self, store: cleanups::Store) {
        *self.cleanup_continuations.lock() = Some(store);
    }

    /// Best effort: the committed deletion journal, not this advisory record,
    /// decides the deletion. A failed write only means cleanup cannot resume
    /// after a restart, which is the behaviour before the record existed.
    async fn record_cleanup_continuation(
        self: &Arc<Self>,
        session_id: &str,
        root: crate::session_workspace::RootIdentity,
    ) {
        let broker = Arc::clone(self);
        let owned = session_id.to_owned();
        let outcome = tokio::task::spawn_blocking(move || {
            match broker.cleanup_continuations.lock().as_mut() {
                Some(store) => store.record(&owned, root),
                None => Ok(()),
            }
        })
        .await;
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(session = %session_id, %error,
                "deleted session cleanup will not resume after a Machine restart"),
            Err(error) => tracing::warn!(session = %session_id, %error,
                "joining cleanup continuation write failed"),
        }
    }

    async fn retire_cleanup_continuation(self: &Arc<Self>, session_id: &str) {
        let broker = Arc::clone(self);
        let owned = session_id.to_owned();
        let outcome = tokio::task::spawn_blocking(move || {
            match broker.cleanup_continuations.lock().as_mut() {
                Some(store) => store.retire(&owned),
                None => Ok(()),
            }
        })
        .await;
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(session = %session_id, %error,
                "retaining cleanup continuation; a later restart will observe it again"),
            Err(error) => tracing::warn!(session = %session_id, %error,
                "joining cleanup continuation retirement failed"),
        }
    }

    /// Finish cleanup that a previous resident process accepted but did not
    /// complete. Each nomination needs the committed terminal deletion, then
    /// the exact original root object; Cargo targets are always rescanned.
    fn resume_cleanup_continuations(self: &Arc<Self>) {
        let broker = Arc::clone(self);
        tokio::spawn(async move {
            let pending = broker
                .cleanup_continuations
                .lock()
                .as_ref()
                .map(cleanups::Store::pending)
                .unwrap_or_default();
            if pending.is_empty() {
                return;
            }
            tracing::info!(sessions = pending.len(), "resuming deleted session cleanup");
            for (session_id, root) in pending {
                if !broker.cancelled_sessions.lock().contains(&session_id) {
                    tracing::warn!(session = %session_id,
                        "cleanup continuation has no committed terminal deletion; leaving it untouched");
                    continue;
                }
                let worktree_roots = broker.args.worktree_root.clone();
                let observed = {
                    let session_id = session_id.clone();
                    tokio::task::spawn_blocking(move || {
                        crate::session_workspace::resume_cleanup_workspace(
                            worktree_roots.for_cleanup(&session_id)?,
                            &session_id,
                            &root,
                        )
                    })
                    .await
                };
                match observed {
                    Ok(Ok(workspace)) => {
                        let command_id = format!("resume-{session_id}");
                        broker.deleted_session_workspaces.lock().insert(
                            session_id.clone(),
                            DeletedWorkspace {
                                workspace,
                                command_id: command_id.clone(),
                            },
                        );
                        let attempt = broker.cleanup_deleted_session(&session_id, &command_id);
                        // Start sessions one at a time without letting a
                        // persistently failing one starve the rest.
                        let _ = tokio::time::timeout(Duration::from_secs(120), attempt).await;
                    }
                    Ok(Err(error))
                        if error
                            .downcast_ref::<crate::session_workspace::CleanupRootChanged>()
                            .is_some() =>
                    {
                        tracing::warn!(session = %session_id,
                            "preserving artifacts: the original worktree root is gone or was replaced; retiring cleanup continuation");
                        broker.retire_cleanup_continuation(&session_id).await;
                    }
                    Ok(Err(error)) => tracing::warn!(session = %session_id, %error,
                        "deleted session cleanup could not be resumed; keeping its continuation"),
                    Err(error) => tracing::warn!(session = %session_id, %error,
                        "joining cleanup resume observation failed"),
                }
            }
        });
    }

    /// Make sure the Session has a durable incarnation before any worker is
    /// declared or adopted. An existing lineage is kept (replayed declarations,
    /// reconnects and wake never rotate it). A build whose writer was not
    /// admitted neither writes nor refuses anything.
    async fn ensure_incarnation(
        self: &Arc<Self>,
        session_id: &str,
        origin: incarnations::Origin,
    ) -> Result<()> {
        match self.incarnations.lock().as_ref() {
            None => return Ok(()),
            Some(store) if !store.writer_enabled() || store.get(session_id).is_some() => {
                return Ok(());
            }
            Some(_) => {}
        }
        let broker = Arc::clone(self);
        let session_id = session_id.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Some(store) = broker.incarnations.lock().as_mut() {
                store.mint(&session_id, origin)?;
            }
            Ok(())
        })
        .await
        .context("joining Session incarnation write")?
    }

    /// Start a new lineage for a reset, committed before its first effect.
    async fn rotate_incarnation(self: &Arc<Self>, session_id: &str) -> Result<()> {
        match self.incarnations.lock().as_ref() {
            Some(store) if store.writer_enabled() => {}
            _ => return Ok(()),
        }
        let broker = Arc::clone(self);
        let session_id = session_id.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Some(store) = broker.incarnations.lock().as_mut() {
                store.rotate(&session_id)?;
            }
            Ok(())
        })
        .await
        .context("joining Session incarnation rotation")?
    }

    /// Drop the record of a Session whose terminal deletion is already committed.
    async fn end_incarnation(self: &Arc<Self>, session_id: &str) -> Result<()> {
        match self.incarnations.lock().as_ref() {
            Some(store) if store.writer_enabled() && store.get(session_id).is_some() => {}
            _ => return Ok(()),
        }
        let broker = Arc::clone(self);
        let session_id = session_id.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Some(store) = broker.incarnations.lock().as_mut() {
                store.end(&session_id)?;
            }
            Ok(())
        })
        .await
        .context("joining Session incarnation retirement")?
    }

    /// See [`DurableStateView::resident_provider_generations`]. The registry
    /// and the worker table are locked one after the other, never together.
    fn resident_provider_generations(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut resident: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut keep = |launch: &StartSession| {
            if !launch.provider_generation_digest.is_empty() {
                resident
                    .entry(launch.provider.clone())
                    .or_default()
                    .insert(launch.provider_generation_digest.clone());
            }
        };
        for launch in self.sessions.lock().values() {
            keep(launch);
        }
        for worker in self.workers.lock().values() {
            if let Some(launch) = worker.snapshot.launch.as_ref() {
                keep(launch);
            }
        }
        resident
    }

    fn durable_state(&self) -> crate::durable_state::DurableState {
        use crate::durable_state::{Continuations, DurableState, Incarnations, Journal};
        let deletion_journal = self
            .deletion_journal
            .lock()
            .as_ref()
            .map(|journal| Journal {
                writer_enabled: journal.writer_enabled(),
                deleted_sessions: journal.deleted().len() as u64,
            });
        let session_incarnations = self.incarnations.lock().as_ref().map(|store| Incarnations {
            writer_enabled: store.writer_enabled(),
            lineages: store.len() as u64,
        });
        let cleanup_continuations =
            self.cleanup_continuations
                .lock()
                .as_ref()
                .map(|store| Continuations {
                    pending: store.pending().len() as u64,
                });
        DurableState {
            schema: DurableState::SCHEMA,
            deletion_journal,
            session_incarnations,
            cleanup_continuations,
        }
    }

    fn has_deleted_session_owner_exit_proof(&self) -> bool {
        #[cfg(test)]
        if self.deleted_session_owner_collected.load(Ordering::Acquire) {
            return true;
        }
        false
    }

    async fn confirm_deleted_session_owner_exit(&self, session_id: &str) -> Result<()> {
        if self.has_deleted_session_owner_exit_proof() {
            return Ok(());
        }
        if self.args.spawn_mode != SpawnMode::SystemdUser {
            anyhow::bail!("direct mode has no process-exit proof");
        }
        prepare_transient_unit(&worker_unit_name(&self.args.socket, session_id)).await
    }

    fn account_session_stopped(&self, session: &str) -> bool {
        if self.account_quiesced_sessions.lock().contains(session) {
            return true;
        }
        // Storage errors cannot restore launch authority.
        !matches!(
            self.args.provider_store.account_session_stopped(session),
            Ok(false)
        )
    }

    /// A named session keeps its exact binding, or moves to a release its
    /// login carries over to. Adoption keeps a live worker's exact binding;
    /// only a `replacing` reload (an adopt-only declaration followed by a reset
    /// that stops that worker first) may move it.
    fn snapshot_donor_binding_invalid(
        &self,
        session_id: &str,
        launch: Option<&StartSession>,
    ) -> bool {
        let Some(launch) = launch else {
            return false;
        };
        if launch.provider_credential_auth_generation.is_some()
            && (launch.provider_account_id.is_default()
                || !crate::provider_account::native_only(&launch.provider))
        {
            return true;
        }
        if launch.provider_account_id.is_default() {
            return false;
        }
        match self
            .args
            .provider_store
            .current_agent_key(session_id)
            .and_then(|key| self.args.provider_store.durable_active_worker_binding(&key))
        {
            Ok(Some((account, binding, active_donor))) => {
                launch.provider_account_id != account
                    || launch.provider_credential_auth_generation != active_donor
                    || binding.is_some_and(|(provider, generation)| {
                        launch.provider != provider
                            || launch.provider_auth_generation != Some(generation)
                    })
            }
            Ok(None) => false,
            Err(_) => true,
        }
    }

    async fn account_binding_matches(
        &self,
        session: &StartSession,
        replacing: bool,
    ) -> Result<bool> {
        account_worker::account_binding_matches_async(self, session, replacing).await
    }

    fn declare_session_if_unpurged(
        &self,
        session: &mut StartSession,
        adopt_only: bool,
        ensure_seq: Option<u64>,
    ) -> bool {
        let mut sessions = self.sessions.lock();
        if let Err(error) = self
            .args
            .provider_store
            .ensure_no_native_purge_active(&session.provider_account_id)
        {
            drop(sessions);
            self.reject_ensure(
                &session.session_id,
                adopt_only,
                ensure_seq,
                format!("{error:#}"),
            );
            return false;
        }
        mcp_launch::declare(&mut sessions, session, adopt_only);
        drop(sessions);
        self.reset_fenced_sessions
            .lock()
            .remove(&session.session_id);
        self.clear_staged_reset_declaration(&session.session_id, ensure_seq);
        self.clear_rejected_adopt_declaration(&session.session_id, ensure_seq);
        true
    }

    fn insert_reset_session_if_unpurged(
        &self,
        session: &StartSession,
        command_id: String,
        incumbent_epoch: Option<String>,
    ) -> bool {
        // Keep the canonical `cancelled_sessions -> sessions` lock order
        // matching worker snapshot validation so reset can never AB-BA deadlock.
        let mut cancelled = self.cancelled_sessions.lock();
        let mut sessions = self.sessions.lock();
        if let Err(error) = self
            .args
            .provider_store
            .ensure_no_native_purge_active(&session.provider_account_id)
        {
            drop(sessions);
            drop(cancelled);
            self.resetting_sessions.lock().remove(&session.session_id);
            self.record_and_ack_reset_outcome(
                &session.session_id,
                command_id,
                incumbent_epoch,
                false,
                true,
                Some(format!("{error:#}")),
            );
            return false;
        }
        cancelled.remove(&session.session_id);
        sessions.insert(session.session_id.clone(), session.clone());
        drop(sessions);
        drop(cancelled);
        self.reset_fenced_sessions
            .lock()
            .remove(&session.session_id);
        true
    }

    async fn ensure_session(self: &Arc<Self>, mut session: StartSession) {
        let ensure_seq =
            Some(active_ensure_ingress_seq().unwrap_or_else(|| self.next_ensure_seq()));
        let gate = self.session_lifecycle_gate(&session.session_id);
        let guard = gate.lock().await;
        if let Err(error) = self.verify_agent_declaration(&mut session) {
            self.reject_admission_ensure(&session, ensure_seq, error);
            return;
        }
        let lease = match self.claim_worker_ensure(&session) {
            Ok(lease) => lease,
            Err(error) => {
                self.reject_admission_ensure(&session, ensure_seq, error);
                return;
            }
        };
        crate::account_admission::worker_scope(
            lease,
            &self.args.provider_store,
            self.ensure_session_in_lifecycle(session, &guard, true, ensure_seq),
        )
        .await;
    }

    async fn ensure_session_in_lifecycle(
        self: &Arc<Self>,
        mut session: StartSession,
        _guard: &tokio::sync::MutexGuard<'_, ()>,
        require_active_lease: bool,
        ensure_seq: Option<u64>,
    ) {
        if let Err(error) = self.verify_agent_declaration(&mut session) {
            self.reject_admission_ensure(&session, ensure_seq, error);
            return;
        }
        if let Some(lease) = crate::account_admission::current()
            && let Err(error) = lease.check_worker(
                &session.provider,
                &session.provider_account_id,
                &session.agent_key(),
            )
        {
            self.reject_admission_ensure(&session, ensure_seq, error);
            return;
        }
        if !self
            .admit_ensure_account_binding(&session, require_active_lease, ensure_seq)
            .await
        {
            return;
        }
        if let Err(error) = self.check_deletion_journal() {
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                format!("Session deletion reader unavailable: {error:#}"),
            );
            return;
        }
        // A delayed controller declaration is not permission to undo deletion.
        // Reset owns its separate fence and clears the tombstone deliberately.
        if self.cancelled_sessions.lock().contains(&session.session_id)
            || self.permanently_deleted(&session.session_id)
        {
            if self.redeclare_reset_fenced_with_launch(&session, ensure_seq) {
                return;
            }
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                "session was deleted; launch declaration was not adopted".into(),
            );
            return;
        }
        if self.launch_adoption_changed(&session) {
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                "execution placement cannot change through worker adoption".into(),
            );
            return;
        }
        // Durable lineage first: no declaration, worker launch or adoption proceeds
        // without one when the writer is admitted.
        let origin = if self.workers.lock().contains_key(&session.session_id) {
            incarnations::Origin::Adopted
        } else {
            incarnations::Origin::Minted
        };
        if let Err(error) = self.ensure_incarnation(&session.session_id, origin).await {
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                format!("durable Session incarnation was not confirmed: {error:#}"),
            );
            return;
        }
        let adopt_only = session.adopt_only;
        let mut session = session;
        // `adopt_only` describes this controller message, not how a future
        // replacement worker should be launched or report its own snapshot.
        session.adopt_only = false;
        if adopt_only {
            self.admit_adopt_only_ensure(session, ensure_seq).await;
            return;
        }
        if !self.declare_session_if_unpurged(&mut session, false, ensure_seq) {
            return;
        }
        let desired_generation = self.desired_generation.lock().clone();
        let (existing, launch_reserved) = match self
            .claim_ensure_slot(&session.session_id, false, &desired_generation)
            .await
        {
            Ok(pair) => pair,
            Err(Some(reason)) => {
                self.reject_ensure(&session.session_id, false, ensure_seq, reason);
                return;
            }
            Err(None) => return,
        };
        match existing {
            Some(Err(worker)) => {
                // This was an idempotent ensure, not a launch. Retain no
                // one-time hint that a later autonomous cutover could reuse.
                if let Some(launch) = self.sessions.lock().get_mut(&session.session_id) {
                    launch.initial_config_preferences = None;
                }
                self.send_controller(Frame::Snapshot {
                    worker: Box::new(worker),
                });
                // A cutover held back for an incomplete declaration may go now.
                self.maybe_cutover(&session.session_id);
                return;
            }
            Some(Ok(worker)) => {
                self.recycle_stale_ensure_worker(&session, worker, &desired_generation)
                    .await
            }
            None => {}
        }
        if let Some(lease) = crate::account_admission::current()
            && lease.replacement().unwrap_or(false)
            && let Err(error) = lease.stop_predecessor(&self.args.provider_store).await
        {
            self.finish_launch(&session.session_id, false);
            self.reject_admission_ensure(&session, ensure_seq, error);
            return;
        }
        self.awaiting_reconnect.lock().remove(&session.session_id);
        self.session_states
            .lock()
            .insert(session.session_id.clone(), WorkerState::Starting);
        if !launch_reserved && !self.launching.lock().insert(session.session_id.clone()) {
            return;
        }
        let broker = Arc::clone(self);
        let lease = crate::account_admission::current();
        tokio::spawn(async move {
            let result = crate::account_admission::worker_scope(
                lease,
                &broker.args.provider_store,
                broker.spawn_with_fallback(session.clone(), None),
            )
            .await;
            broker.finish_launch(&session.session_id, result.is_ok());
            if let Err(error) = result {
                let cancelled = broker.cancelled_sessions.lock();
                if cancelled.contains(&session.session_id) {
                    tracing::debug!(
                        session = %session.session_id,
                        %error,
                        "deleted session launch stopped"
                    );
                    return;
                }
                if broker
                    .resetting_sessions
                    .lock()
                    .contains_key(&session.session_id)
                {
                    tracing::debug!(
                        session = %session.session_id,
                        %error,
                        "superseded worker launch stopped for context reset"
                    );
                    return;
                }
                tracing::error!(session = %session.session_id, reason = crate::logs::failure_reason(&error), error = %format!("{error:#}"), "worker launch failed");
                broker.record_launch_failure(&session.session_id, &error);
                broker.reject_admission_command(
                    &session.session_id,
                    format!("ensure:{}", session.session_id),
                    &error,
                );
                drop(cancelled);
            }
        });
    }

    fn admit_reset_deletion_journal(&self, session_id: &str) -> Result<()> {
        if let Some(journal) = self.deletion_journal.lock().as_ref() {
            journal.check()?;
            ensure!(
                !journal.deleted().contains(session_id),
                "Session ID is durably deleted"
            );
        }
        Ok(())
    }

    async fn reset_session(self: &Arc<Self>, session: StartSession, command_id: String) {
        self.reset_session_inner(session, None, command_id, false)
            .await;
    }

    #[cfg(test)]
    async fn quiesce_account_session(
        self: &Arc<Self>,
        session_id: String,
        command_id: String,
        account_id: crate::provider_account::ProviderAccountId,
    ) {
        self.quiesce_account_session_for_agent(session_id, command_id, account_id, None)
            .await;
    }

    async fn quiesce_account_session_for_agent(
        self: &Arc<Self>,
        session_id: String,
        command_id: String,
        account_id: crate::provider_account::ProviderAccountId,
        agent_no: Option<u32>,
    ) {
        if agent_no == Some(0) {
            self.command_rejected(&session_id, command_id, "agent_identity_changed".into());
            return;
        }
        let key = crate::provider_account::SessionAgentKey::new(&session_id, agent_no.unwrap_or(1));
        let gate = self.session_lifecycle_gate(&session_id);
        let (ticket, _guard) = match self.lock_worker_stop(&key, Some(&account_id), &gate).await {
            Ok(locked) => locked,
            Err(error) => {
                self.reject_admission_command(&session_id, command_id, &error);
                return;
            }
        };
        let session = self.sessions.lock().get(&session_id).cloned();
        let scope_matches = !account_id.is_default()
            && match &session {
                Some(session) => session.provider_account_id == account_id,
                None => {
                    self.absent_account_session_matches(&session_id, &account_id)
                        .await
                }
            };
        if !scope_matches {
            self.command_rejected(
                &session_id,
                command_id,
                "named account session scope mismatch".into(),
            );
            return;
        }
        // PID-map loss alone proves nothing. New journals retain the exact
        // contained launch; legacy unknown ownership still refuses recovery.
        if session.is_none()
            && self.args.spawn_mode == SpawnMode::Direct
            && !self.direct_account_stop_recoverable(&session_id, &account_id)
        {
            self.command_rejected(
                &session_id,
                command_id,
                "account stop requires process ownership reconciliation".into(),
            );
            return;
        }
        if let Err(error) = self.args.provider_store.stop_account_session_scoped(
            &session_id,
            &account_id,
            &command_id,
        ) {
            self.command_rejected(
                &session_id,
                command_id,
                format!("account stop persistence unconfirmed: {error:#}"),
            );
            return;
        }
        let mut departing_cleanup = wrap_up::capture_departing_cleanup(self, &session_id);
        self.cancelled_sessions.lock().insert(session_id.clone());
        self.account_quiesced_sessions
            .lock()
            .insert(session_id.clone());
        if let Some(session) = &session {
            self.revoke_cache_protection(session, &session_id, "account_quiesced");
        }
        if let Some(ticket) = ticket
            && let Err(error) = self.stop_admission_worker_locked(&session_id, ticket).await
        {
            self.release_departing_cleanup_and_republish(&mut departing_cleanup);
            self.reject_admission_command(&session_id, command_id, &error);
            return;
        }
        // A concurrent launch can outlive its Stop command. Keep the fence and
        // let the caller retry once that launch has observed cancellation.
        if self.launching.lock().contains(&session_id) {
            self.release_departing_cleanup_and_republish(&mut departing_cleanup);
            self.command_rejected(
                &session_id,
                command_id,
                "worker launch cancellation is pending".into(),
            );
            return;
        }
        let snapshot = self
            .workers
            .lock()
            .get(&session_id)
            .map(|worker| worker.snapshot.clone());
        if !self.force_recycle_failed_start(&session_id).await {
            self.release_departing_cleanup_and_republish(&mut departing_cleanup);
            self.command_rejected(
                &session_id,
                command_id,
                "account worker stop is unconfirmed".into(),
            );
            return;
        }
        self.awaiting_reconnect.lock().remove(&session_id);
        self.clear_pending_commands_and_retire_unhanded(&session_id);
        let _ = self.mark_dormant_exited_and_invalidate_drain(&session_id);
        if let Some(mut snapshot) = snapshot {
            snapshot.state = WorkerState::Exited;
            snapshot.current_turn_id = None;
            snapshot.background_tasks = Some(0);
            snapshot.exit_detail = Some("account worker stopped".into());
            // Direct mode confirms the leader, not detached descendants.
            // Do not manufacture a zero background-task count from that ACK.
            if self.args.spawn_mode == SpawnMode::Direct {
                snapshot.background_tasks = None;
            }
            self.send_controller(Frame::Snapshot {
                worker: Box::new(snapshot),
            });
        }
        // Retain the declaration, native thread and launch fence. The account
        // lifecycle must separately authorize any future resume.
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id,
            command_id,
            accepted: true,
            reason: None,
        });
    }

    /// Called only by current Controller migration admission, never ordinary
    /// Ensure/Reset. Preparing a declaration must not start a worker.
    // Wire dispatch remains gated until Controller admission is connected.
    async fn readmit_account_session(
        self: &Arc<Self>,
        mut session: StartSession,
        binding: &crate::provider_account::PreparedBinding,
    ) -> Result<()> {
        // Serialize durable stop-marker release and broker declaration against
        // account-scoped purge/fence operations, always taking the account gate
        // before the per-session lifecycle lock.
        let _account_gate = self
            .lock_optional_account_fence(&session.provider_account_id)
            .await;
        let id = session.session_id.clone();
        let id = &id;
        let gate = self.session_lifecycle_gate(id);
        let _guard = gate.lock().await;
        self.verify_agent_declaration(&mut session)?;
        if let Some(lease) = crate::account_admission::current() {
            lease.check_worker(
                &session.provider,
                &session.provider_account_id,
                &session.agent_key(),
            )?;
        }
        self.check_deletion_journal()?;
        if let Some(journal) = self.deletion_journal.lock().as_ref() {
            ensure!(!journal.deleted().contains(id), "session was deleted");
        }
        ensure!(
            !self.launching.lock().contains(id)
                && !self.workers.lock().contains_key(id)
                && !self.direct_worker_pids.lock().contains_key(id),
            "worker cleanup is pending"
        );
        let previous = self.sessions.lock().get(id).cloned();
        if let Some(mut previous) = previous {
            readmission::rebind(&mut previous, &session);
            // Initial ACP preferences are not immutable account context.
            previous
                .initial_config_preferences
                .clone_from(&session.initial_config_preferences);
            ensure!(previous == session, "readmission changed session context");
        } else {
            ensure!(
                !self.cancelled_sessions.lock().contains(id),
                "removed session cannot be readmitted"
            );
        }
        // No await after local release. Old worker registrations still fail:
        // the exit journal remains exited until a subsequent real spawn.
        self.args
            .provider_store
            .ensure_no_native_purge_active(&session.provider_account_id)?;
        self.args
            .provider_store
            .readmit_native_session(binding, &session)?;
        {
            let mut sessions = self.sessions.lock();
            self.args
                .provider_store
                .ensure_no_native_purge_active(&session.provider_account_id)?;
            sessions.insert(id.clone(), session.clone());
        }
        self.clear_pending_commands_and_retire_unhanded(id);
        self.awaiting_reconnect.lock().remove(id);
        let _ = self.mark_dormant_exited_and_invalidate_drain(id);
        self.account_quiesced_sessions.lock().remove(id);
        self.release_tombstone(id);
        Ok(())
    }

    fn arm_reconnect_timeout(self: &Arc<Self>, session_id: String) {
        if self.args.spawn_mode != SpawnMode::SystemdUser
            || !self.awaiting_reconnect.lock().insert(session_id.clone())
        {
            return;
        }
        let broker = Arc::clone(self);
        tokio::spawn(async move {
            broker.pauses.sleep(WORKER_HEARTBEAT_TIMEOUT).await;
            if !broker.awaiting_reconnect.lock().remove(&session_id)
                || broker.workers.lock().contains_key(&session_id)
                || !broker.sessions.lock().contains_key(&session_id)
                || broker.has_any_crashed_drain_fence_for_session(&session_id)
            {
                return;
            }
            let unit = worker_unit_name(&broker.args.socket, &session_id);
            // A Controller re-declares every known session after each
            // reconnect, including one whose worker already crashed during
            // startup. With no unit left nothing can reconnect, so report the
            // terminal state without an extreme recovery or a futile stop.
            let active = Command::new("systemctl")
                .args(["--user", "is-active", &unit])
                .output();
            if let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(10), active).await
                && worker_unit_gone(&String::from_utf8_lossy(&output.stdout))
            {
                tracing::info!(
                    session = %session_id,
                    "declared worker has no running unit; reporting it stopped"
                );
                broker.publish_session_state(&session_id, WorkerState::Crashed);
                return;
            }
            tracing::error!(
                session = %session_id,
                "declared worker never reconnected; applying session-level extreme recovery"
            );
            let stop = Command::new("systemctl")
                .args(["--user", "stop", &unit])
                .status();
            match tokio::time::timeout(Duration::from_secs(10), stop).await {
                Ok(Ok(status)) if status.success() => {}
                Ok(Ok(status)) => {
                    tracing::warn!(session = %session_id, %status, "stopping missing worker unit failed")
                }
                Ok(Err(error)) => {
                    tracing::warn!(session = %session_id, %error, "stopping missing worker unit failed")
                }
                Err(_) => {
                    tracing::warn!(session = %session_id, "stopping missing worker unit timed out")
                }
            }
            broker.publish_session_state(&session_id, WorkerState::Crashed);
        });
    }

    async fn spawn_with_fallback(
        &self,
        session: StartSession,
        session_fallback: Option<String>,
    ) -> Result<()> {
        // Previous generations may predate this mandatory launch field. They
        // must never be tried as an implicit recovery path for a bound worker.
        // A cutover's own retired generation is not implicit: it served this
        // exact launch (account, native binding, execution binding) until the
        // ordered stop, so it remains the bound session's only fallback.
        let bound =
            session.execution_binding.is_some() || !session.provider_account_id.is_default();
        if bound && session_fallback.is_none() {
            return self.spawn_and_wait_ready(&session).await;
        }
        let machine_previous = if bound {
            None
        } else {
            self.previous_generation.lock().clone()
        };
        let generation_key = (session.generation.clone(), session.provider.clone());
        let desired_is_unhealthy = self
            .unhealthy_generations
            .lock()
            .contains_key(&generation_key);
        let mut selected = session.clone();
        if desired_is_unhealthy
            && let Some(previous) = session_fallback
                .clone()
                .or_else(|| machine_previous.clone())
        {
            selected.generation = previous;
            selected.fallback_for = Some(session.generation.clone());
            self.pin_fallback(
                &selected.session_id,
                &selected.generation,
                &session.generation,
            );
        }
        match self.spawn_and_wait_ready(&selected).await {
            Ok(()) => {
                if selected.generation == session.generation {
                    self.unpin_fallback(&session.session_id);
                }
                Ok(())
            }
            Err(error) => {
                if !worker_generation_failure_allows_fallback(&error) {
                    self.clear_generation_failures_for_session(&selected.session_id);
                    self.unpin_fallback(&selected.session_id);
                    return Err(error);
                }
                if self
                    .check_worker_launch_allowed(&selected.session_id)
                    .is_err()
                {
                    return Err(error);
                }
                {
                    let cancelled = self.cancelled_sessions.lock();
                    if cancelled.contains(&selected.session_id) {
                        return Err(error);
                    }
                    // A session-local resume failure must not quarantine a
                    // generation that another worker has already proved
                    // healthy. The failing session can still use its pinned
                    // fallback below; only an unproven rollout is held back
                    // globally while a canary establishes readiness.
                    self.quarantine_generation_if_unproven(
                        &selected.generation,
                        &selected.provider,
                        &selected.session_id,
                    );
                }
                let fallback = session_fallback.clone().or(machine_previous);
                if let Some(previous) = fallback.filter(|previous| *previous != selected.generation)
                {
                    tracing::warn!(
                        session = %selected.session_id,
                        failed_generation = %selected.generation,
                        fallback_generation = %previous,
                        error = %format!("{error:#}"),
                        "worker generation failed; falling back"
                    );
                    selected.generation = previous;
                    selected.fallback_for = Some(session.generation.clone());
                    self.pin_fallback(
                        &selected.session_id,
                        &selected.generation,
                        &session.generation,
                    );
                    self.spawn_and_wait_ready(&selected).await.with_context(|| {
                        format!("fallback after generation launch failed: {error:#}")
                    })
                } else {
                    Err(error)
                }
            }
        }
    }

    /// Admit one cold launch: a bounded number start at once, and each waits
    /// (bounded) until the Device has headroom for its startup peak. The
    /// Controller's memory reclaim frees headroom meanwhile. The reservation
    /// lasts until the worker is ready or the launch ends.
    async fn admit_launch(&self, session_id: &str) -> Result<LaunchAdmission> {
        let slot = LAUNCH_SLOTS
            .acquire()
            .await
            .context("launch admission is closed")?;
        let started = Instant::now();
        let outcome = self.reserve_launch_memory(session_id).await;
        let waited_ms = started.elapsed().as_millis();
        match outcome {
            crate::launch_ledger::Admission::Reserved {
                reservation,
                waited,
            } => {
                if waited {
                    tracing::info!(
                        session = session_id,
                        waited_ms,
                        "worker launch admitted after waiting for memory headroom"
                    );
                }
                Ok(LaunchAdmission {
                    _slot: slot,
                    _reservation: reservation,
                })
            }
            crate::launch_ledger::Admission::Cancelled => {
                anyhow::bail!("session {session_id} was deleted during launch")
            }
            crate::launch_ledger::Admission::Exhausted => {
                tracing::warn!(
                    session = session_id,
                    waited_ms,
                    "worker launch refused without memory headroom"
                );
                anyhow::bail!(
                    "{LAUNCH_REFUSED_FOR_MEMORY} after waiting {}s; retry once idle sessions hibernate",
                    LAUNCH_ADMISSION_WAIT.as_secs()
                )
            }
        }
    }

    fn direct_account_stop_recoverable(
        &self,
        session: &str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> bool {
        self.args
            .provider_store
            .reconcile_account_worker_boot(session)
            .is_ok()
            && self
                .args
                .provider_store
                .account_worker_exit_current(session)
                .ok()
                .flatten()
                .is_some_and(|receipt| {
                    receipt.account == *account
                        && (receipt.tree_exited || receipt.containment.is_some())
                })
    }

    fn set_desired_generation(&self, generation: String, worker_command: Option<String>) {
        {
            let mut commands = self.generation_commands.lock();
            if let Some(worker_command) = worker_command {
                commands.insert(generation.clone(), PathBuf::from(worker_command));
            }
            if let Some(current) = commands.get(&generation) {
                self.args.provider_store.set_worker_command(current.clone());
            }
        }
        let live_fallback = self
            .workers
            .lock()
            .values()
            .find(|worker| {
                worker.snapshot.generation != generation
                    && matches!(
                        worker.snapshot.state,
                        WorkerState::Running | WorkerState::Busy | WorkerState::Draining
                    )
            })
            .map(|worker| worker.snapshot.generation.clone());
        let mut generation_changed = false;
        let previous = {
            let mut desired = self.desired_generation.lock();
            if *desired == generation {
                None
            } else if desired.is_empty() {
                *desired = generation.clone();
                generation_changed = true;
                None
            } else {
                let old_desired = std::mem::replace(&mut *desired, generation.clone());
                let previous = live_fallback.clone().unwrap_or(old_desired);
                generation_changed = true;
                *self.previous_generation.lock() = Some(previous.clone());
                Some(previous)
            }
        };
        if generation_changed {
            self.healthy_generations.lock().clear();
            let retained: HashSet<String> = {
                let mut targets = self.fallback_targets.lock();
                targets.retain(|_, failed| failed == &generation);
                targets.keys().cloned().collect()
            };
            self.fallback_pins
                .lock()
                .retain(|session_id, _| retained.contains(session_id));
        }
        if let Some(previous) = previous {
            tracing::info!(%previous, desired = %generation, "worker generation rollout started");
        }
        if self.previous_generation.lock().is_none() {
            let live_previous = self
                .workers
                .lock()
                .values()
                .find(|worker| worker.snapshot.generation != generation)
                .map(|worker| worker.snapshot.generation.clone());
            if let Some(previous) = live_previous {
                *self.previous_generation.lock() = Some(previous.clone());
                tracing::info!(%previous, desired = %generation, "adopted live fallback generation");
            }
        }
        let desired_supports_donor =
            mcp_launch::generation_supports_donor_worker_sync(self, &generation);
        let sessions: Vec<String> =
            self.workers
                .lock()
                .values()
                .filter(|worker| {
                    let needs_donor =
                        worker.snapshot.launch.as_ref().is_some_and(|launch| {
                            launch.provider_credential_auth_generation.is_some()
                        });
                    (!needs_donor || desired_supports_donor)
                        && worker.snapshot.generation != generation
                        && self
                            .fallback_pins
                            .lock()
                            .get(&worker.snapshot.session_id)
                            .is_none_or(|pinned| pinned != &worker.snapshot.generation)
                })
                .map(|worker| worker.snapshot.session_id.clone())
                .collect();
        for session_id in sessions {
            let snapshot = if let Some(worker) = self.workers.lock().get_mut(&session_id) {
                worker.snapshot.drain_requested = true;
                Some(worker.snapshot.clone())
            } else {
                None
            };
            if let Some(snapshot) = snapshot {
                self.send_controller(Frame::Snapshot {
                    worker: Box::new(snapshot),
                });
            }
            self.route_worker(&session_id, WorkerCommand::Drain);
        }
    }

    fn update_from_event(
        &self,
        session_id: &str,
        connection_id: u64,
        runtime_seq: u64,
        event: &RuntimeEvent,
    ) -> Vec<String> {
        let mut workers = self.workers.lock();
        let Some(worker) = workers
            .get_mut(session_id)
            .filter(|w| w.connection_id == connection_id)
        else {
            return Vec::new();
        };
        if self.handle_historical_replay_if_stale(session_id, worker, runtime_seq, event) {
            return Vec::new();
        }
        worker.snapshot.last_runtime_seq = worker.snapshot.last_runtime_seq.max(runtime_seq);
        worker.snapshot.observe_native_thread(event);
        match event {
            RuntimeEvent::Ready { .. } => {
                worker.snapshot.state = WorkerState::Running;
                worker.snapshot.exit_detail = None;
                worker.validated_terminal_detail = None;
                self.clear_terminal_exit_state(session_id);
            }
            RuntimeEvent::Status { state, detail } => {
                if matches!(state, WorkerState::Exited | WorkerState::Crashed) {
                    self.read_stops.cancel(session_id);
                }
                self.apply_broker_status_event(
                    session_id,
                    worker,
                    runtime_seq,
                    *state,
                    detail.as_deref(),
                );
            }
            RuntimeEvent::TurnStarted {
                turn_id,
                command_id,
            } => {
                self.apply_turn_started_event(session_id, worker, runtime_seq, turn_id, command_id);
            }
            RuntimeEvent::TurnEnded { turn_id, .. } => {
                if worker.snapshot.current_turn_id.as_deref() == Some(turn_id) {
                    self.read_stops.cancel(session_id);
                    worker.snapshot.current_turn_id = None;
                }
                self.dispatched_prompts.lock().mark_acked_by_turn(
                    session_id,
                    &worker.epoch,
                    turn_id,
                );
            }
            RuntimeEvent::PermissionRequest { request_id, .. } => {
                if !worker.snapshot.pending_permissions.contains(request_id) {
                    worker.snapshot.pending_permissions.push(request_id.clone());
                }
            }
            RuntimeEvent::PermissionResolved { request_id, .. } => {
                worker
                    .snapshot
                    .pending_permissions
                    .retain(|pending| pending != request_id);
            }
            RuntimeEvent::ConfigOptions { options } => {
                worker.snapshot.config_options = Some(options.clone());
            }
            RuntimeEvent::ContextUsage { used, size, .. } => {
                worker.snapshot.context_used = Some(*used);
                worker.snapshot.context_size = Some(*size);
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::background_tasks_count(update).is_some() =>
            {
                worker.snapshot.apply_background_tasks_update(update);
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::native_cycle(update).is_some() =>
            {
                let cycle = crate::runtime_wire::native_cycle(update).flatten();
                worker.snapshot.native_cycle_active = cycle.is_some();
                worker.snapshot.native_cycle_id = cycle;
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::uncertain_effect(update).is_some() =>
            {
                if let Some(effect) = crate::runtime_wire::uncertain_effect(update) {
                    crate::runtime_wire::merge_uncertain_effect(
                        &mut worker.snapshot.uncertain_effect,
                        effect,
                    );
                }
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::current_turn_support(update).is_some() =>
            {
                worker.snapshot.supports_current_turn =
                    crate::runtime_wire::current_turn_support(update).unwrap_or(false);
                if let Some(raw) = crate::runtime_wire::wrap_up_steering_support(update) {
                    worker.raw_wrap_up_steering = raw;
                }
            }
            RuntimeEvent::UndeliveredPrompt { command_id, .. } => {
                Self::note_broker_prompt_event_retired(worker, runtime_seq);
                self.dispatched_prompts
                    .lock()
                    .mark_acked(session_id, command_id);
            }
            RuntimeEvent::AgentSessionId { .. }
            | RuntimeEvent::Update { .. }
            | RuntimeEvent::ScheduleWakeup { .. }
            | RuntimeEvent::CommandRejected { .. }
            | RuntimeEvent::Error { .. } => {}
        }
        let state = worker.snapshot.state;
        let generation = worker.snapshot.generation.clone();
        drop(workers);
        self.session_states
            .lock()
            .insert(session_id.to_owned(), state);
        // RemoteSink publishes startup readiness as Status::Running. Ready is
        // retained for older peers, but is not emitted by current ACP workers.
        // Ignoring Running leaves a working generation "unproven", so one
        // missing native thread can quarantine it for every new session.
        if !matches!(
            event,
            RuntimeEvent::Ready { .. }
                | RuntimeEvent::Status {
                    state: WorkerState::Running,
                    ..
                }
        ) || generation != *self.desired_generation.lock()
        {
            return Vec::new();
        }
        let provider = self
            .sessions
            .lock()
            .get(session_id)
            .map_or_else(String::new, |session| session.provider.clone());
        if provider.is_empty() {
            return Vec::new();
        }
        self.rehabilitate_generation(&generation, &provider)
    }

    async fn worker_disconnected(
        self: &Arc<Self>,
        session_id: String,
        peer: WorkerPeer,
        exit_detail: Option<String>,
    ) {
        let admission = self.serialized_cutovers.lock().remove(&session_id);
        if !self.sessions.lock().contains_key(&session_id) {
            let permanent_delete = self
                .permanently_deleted_sessions
                .lock()
                .contains(&session_id);
            self.clear_crashed_drain(&session_id, "session was deleted", permanent_delete);
            self.session_states.lock().remove(&session_id);
            self.pending_commands.lock().remove(&session_id);
            self.clear_terminal_exit_state(&session_id);
            self.unpin_fallback(&session_id);
            crate::account_admission::settle_worker(admission, &self.args.provider_store).await;
            return;
        }
        if self
            .try_finish_crashed_drain_disconnect(&session_id, &peer)
            .await
        {
            crate::account_admission::settle_worker(admission, &self.args.provider_store).await;
            return;
        }
        let old_generation = self.replacing.lock().remove(&session_id);
        let Some(old_generation) = old_generation else {
            self.finalize_unreplaced_disconnect(session_id, peer, exit_detail);
            crate::account_admission::settle_worker(admission, &self.args.provider_store).await;
            return;
        };
        self.terminal_exits.lock().remove(&session_id);
        let desired_generation = self.desired_generation.lock().clone();
        let session = {
            // In place: a failed reset's next declaration is never overwritten.
            let mut sessions = self.sessions.lock();
            sessions
                .get_mut(&session_id)
                .filter(|_| !self.reset_fenced_sessions.lock().contains_key(&session_id))
                .map(|session| {
                    // A thread that never received a prompt has no Provider transcript;
                    // the replacement opens a fresh one instead of a strict resume.
                    session.agent_session_id = peer.snapshot.resumable_agent_session_id();
                    session.generation = desired_generation;
                    session.fallback_for = None;
                    session.clone()
                })
        };
        let Some(session) = session else {
            crate::account_admission::settle_worker(admission, &self.args.provider_store).await;
            return;
        };
        self.session_states
            .lock()
            .insert(session_id.clone(), WorkerState::Starting);
        if !self.launching.lock().insert(session_id.clone()) {
            crate::account_admission::settle_worker(admission, &self.args.provider_store).await;
            return;
        }
        let broker = Arc::clone(self);
        tokio::spawn(async move {
            let result = crate::account_admission::worker_scope(
                admission,
                &broker.args.provider_store,
                async {
                    let _permit = broker.cutover_permit(&session_id).await;
                    if let Some(lease) = crate::account_admission::current() {
                        lease.stop_predecessor(&broker.args.provider_store).await?;
                    }
                    broker
                        .spawn_with_fallback(session, Some(old_generation.clone()))
                        .await
                },
            )
            .await;
            broker.finish_launch(&session_id, result.is_ok());
            match result {
                Ok(()) => {
                    tracing::info!(session = %session_id, %old_generation, "worker generation cutover launched")
                }
                Err(error) => {
                    let cancelled = broker.cancelled_sessions.lock();
                    if cancelled.contains(&session_id)
                        || broker.resetting_sessions.lock().contains_key(&session_id)
                    {
                        tracing::debug!(session = %session_id, %error, "cancelled session rollout stopped");
                        return;
                    }
                    tracing::error!(session = %session_id, %old_generation, error = %format!("{error:#}"), "worker cutover and fallback failed");
                    let detail = broker.record_launch_failure(&session_id, &error);
                    broker.command_rejected(&session_id, format!("rollout:{session_id}"), detail);
                    drop(cancelled);
                }
            }
        });
    }

    /// Wait for a rollout launch slot. A session someone is waiting on (a
    /// queued prompt or other command) starts at once without one, as does a
    /// deleted session, which only needs to observe its cancellation.
    async fn cutover_permit(&self, session_id: &str) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let started = Instant::now();
        let semaphore = Arc::clone(&self.cutover_launches);
        let acquire = semaphore.acquire_owned();
        tokio::pin!(acquire);
        loop {
            tokio::select! {
                permit = &mut acquire => {
                    let waited = started.elapsed();
                    if waited >= Duration::from_secs(1) {
                        tracing::info!(session = %session_id, waited_ms = waited.as_millis() as u64,
                            "rollout replacement waited for a launch slot");
                    }
                    return permit.ok();
                }
                () = tokio::time::sleep(CUTOVER_PRIORITY_POLL) => {
                    let waited_on = self
                        .pending_commands
                        .lock()
                        .get(session_id)
                        .is_some_and(|queue| !queue.is_empty());
                    if waited_on || self.cancelled_sessions.lock().contains(session_id) {
                        tracing::info!(session = %session_id, waited_ms = started.elapsed().as_millis() as u64,
                            "rollout replacement started ahead of the launch queue");
                        return None;
                    }
                }
            }
        }
    }

    async fn spawn_worker(&self, session: &StartSession) -> Result<worker_launch::WorkerExit> {
        self.check_backend_worker(session).await?;
        let lease = self.worker_dispatch_admission(session)?;
        if let Some(lease) = &lease {
            lease.before_worker_spawn(&self.args.provider_store).await?;
        }
        // Collect the preceding worker before resolving portable credentials.
        // It may take seconds to stop and collect a transient unit.
        self.check_worker_launch_allowed(&session.session_id)?;
        self.await_previous_worker_exit(session).await?;
        self.check_worker_launch_allowed(&session.session_id)?;
        let provider = self.resolve_launch_provider(session).await?;
        let session_environment = self.prepare_launch_environment(session, &provider).await?;
        let worker_command = self
            .launch_worker_command(session, provider.as_ref())
            .await?;
        let network = self.worker_network(session, provider.as_ref())?;
        // A bound worker is only the runtime; its cwd may belong to another
        // Machine. The target Manager owns that binding's cache environment.
        // Only caller-owned local ACP workspaces use the broker's cwd here.
        let storage_environment = if worker_launch::uses_native_workspace(session) {
            self.args
                .worktree_root
                .storage_environment(Path::new(&session.cwd))?
        } else {
            BTreeMap::new()
        };
        let dispatch_id = (lease.is_some() && self.args.spawn_mode == SpawnMode::SystemdUser)
            .then(uuid::Uuid::new_v4);
        let mut command = match self.args.spawn_mode {
            SpawnMode::Direct => {
                let mut command = Command::new(&worker_command);
                if let Some(provider) = &provider {
                    worker_environment::apply(
                        &mut command,
                        &self.args.worker_environment,
                        &provider.remove_environment,
                        &provider.remove_environment_prefixes,
                        &provider.environment,
                    );
                } else {
                    command.envs(&self.args.worker_environment);
                }
                worker_environment::remove_shell_init_guards(&mut command);
                for (name, value) in &session_environment {
                    command.env(name, value);
                }
                command.envs(&storage_environment);
                command
            }
            SpawnMode::SystemdUser => {
                let mut command = Command::new("systemd-run");
                let unit = worker_unit_name(&self.args.socket, &session.session_id);
                command.args([
                    "--user",
                    "--quiet",
                    "--wait",
                    "--collect",
                    "--service-type=exec",
                    "--property=KillMode=control-group",
                    "--property=Restart=no",
                    "--property=Delegate=yes",
                    "--property=TimeoutStopSec=15s",
                    "--property=Slice=cowboy-agents.slice",
                    &format!("--unit={unit}"),
                ]);
                self.apply_worker_network(&mut command, session, network)
                    .await;
                // A unit starts from the user manager's environment, which a
                // desktop login fills with its shell-initialization guards.
                command.arg(worker_environment::unset_shell_init_guards_property());
                for (name, _) in std::env::vars().filter(|(name, _)| {
                    let inherited = matches!(
                        name.as_str(),
                        "HOME" | "USER" | "LOGNAME" | "PATH" | "NPM_CONFIG_PREFIX" | "RUST_LOG"
                    ) || name.starts_with("COWBOY_ACP_");
                    inherited
                        && !provider.as_ref().is_some_and(|provider| {
                            provider.remove_environment.contains(name)
                                || provider
                                    .remove_environment_prefixes
                                    .iter()
                                    .any(|prefix| name.starts_with(prefix))
                        })
                }) {
                    command.arg(format!("--setenv={name}"));
                }
                for (name, value) in &self.args.worker_environment {
                    if !provider.as_ref().is_some_and(|provider| {
                        provider.remove_environment.contains(name)
                            || provider
                                .remove_environment_prefixes
                                .iter()
                                .any(|prefix| name.starts_with(prefix))
                    }) {
                        command.arg(format!("--setenv={name}={value}"));
                    }
                }
                if let Some(provider) = &provider {
                    for (name, value) in &provider.environment {
                        command.env(name, value);
                        command.arg(format!("--setenv={name}"));
                    }
                }
                for (name, value) in &session_environment {
                    command.env(name, value);
                    command.arg(format!("--setenv={name}"));
                }
                for (name, value) in &storage_environment {
                    command.env(name, value);
                    command.arg(format!("--setenv={name}"));
                }
                if let Some(fallback_for) = &session.fallback_for {
                    command.arg(format!("--setenv=COWBOY_FALLBACK_FOR={fallback_for}"));
                }
                if !session.provider_account_id.is_default() {
                    command.arg(format!("--setenv={}", systemd_exit::LAUNCH_ENV));
                    command.arg("--pipe");
                    command.stdin(std::process::Stdio::piped());
                }
                if let Some(dispatch) = dispatch_id {
                    command.arg(format!(
                        "--setenv={}={dispatch}",
                        crate::account_admission::WORKER_DISPATCH_ENV
                    ));
                }
                worker_launch::append_worker(&mut command, session, &worker_command);
                command
            }
        };
        self.push_worker_args(&mut command, &worker_command, session)
            .await?;
        if self.args.spawn_mode == SpawnMode::Direct {
            // If the broker runtime itself disappears, Tokio dropping the
            // reaper must not orphan a macOS worker outside our ownership.
            command.kill_on_drop(true);
            // Make the worker the leader of an isolated process group. The
            // bounded watchdog can then terminate its whole provider subtree,
            // not just the worker parent.
            command.as_std_mut().process_group(0);
        }
        self.launch_worker_process(session, command, provider.as_ref(), lease, dispatch_id)
            .await
    }
}

fn session_context_environment(
    session: &StartSession,
    configuration: &cowboy_provider_sdk::ConfigurationBehavior,
) -> Result<Vec<(&'static str, String)>> {
    let mut environment = match (session.context_window, session.auto_compact_token_limit) {
        (None, None) => Vec::new(),
        (Some(window), Some(compact))
            if crate::deepseek_context::from_launch_values(configuration, window, compact)
                .is_some() =>
        {
            vec![
                (
                    crate::deepseek_context::SESSION_CONTEXT_WINDOW_ENV,
                    window.to_string(),
                ),
                (
                    crate::deepseek_context::SESSION_AUTO_COMPACT_TOKEN_LIMIT_ENV,
                    compact.to_string(),
                ),
            ]
        }
        _ => {
            anyhow::bail!(
                "invalid context budget for provider {}: window={:?}, compact={:?}",
                session.provider,
                session.context_window,
                session.auto_compact_token_limit
            )
        }
    };
    let cache_provider = crate::deepseek_cache::supported_behavior(configuration);
    if cache_provider {
        // Legacy launch snapshots predate the additive policy field. Match
        // the opt-in product default (`false`) so unconfigured sessions never
        // silently trigger paid keepalive replays.
        let enabled = session.cache_protection.unwrap_or(false);
        environment.push((
            crate::deepseek_cache::SESSION_POLICY_ENV,
            if enabled { "auto" } else { "off" }.to_owned(),
        ));
    } else if session.cache_protection.is_some() {
        anyhow::bail!(
            "cache protection is unavailable for provider {}",
            session.provider
        );
    }
    Ok(environment)
}

/// `systemd-run --collect` removes a transient unit asynchronously after its
/// process exits. A rolling cutover learns about the disconnect before that
/// collection finishes, so immediately reusing the stable per-session unit name
/// races systemd with "already loaded or has a fragment file". Wait for the
/// unit to disappear before either the desired generation or its fallback is
/// launched. A brand-new session returns `not-found` immediately.
async fn prepare_transient_unit(unit: &str) -> Result<()> {
    let started = tokio::time::Instant::now();
    let deadline = started + TRANSIENT_UNIT_COLLECT_TIMEOUT;
    let mut stopped_orphan = false;
    loop {
        let output = Command::new("systemctl")
            .args([
                "--user",
                "show",
                unit,
                "--property=LoadState",
                "--property=ActiveState",
            ])
            .output()
            .await
            .with_context(|| format!("checking transient worker unit {unit}"))?;
        let fields = String::from_utf8_lossy(&output.stdout);
        let load_state = systemd_show_value(&fields, "LoadState").unwrap_or_default();
        let active_state = systemd_show_value(&fields, "ActiveState").unwrap_or_default();
        if transient_unit_collected(&load_state) {
            return Ok(());
        }
        // Reaching spawn_worker means this broker has no attached peer and no
        // launch owner for the session. An active same-name transient unit is
        // therefore an orphan from the retired broker socket, not a worker we
        // can safely adopt. Stop that exact per-session unit once, then wait for
        // --collect to remove it before reusing the stable name.
        if !stopped_orphan
            && matches!(active_state.as_str(), "active" | "activating")
            && started.elapsed() >= ORPHAN_EXIT_GRACE
        {
            tracing::warn!(%unit, %active_state, "recycling orphaned transient worker unit");
            let status = Command::new("systemctl")
                .args(["--user", "stop", unit])
                .status()
                .await
                .with_context(|| format!("stopping orphaned transient worker unit {unit}"))?;
            if !status.success() {
                // `show` and `stop` are necessarily separate systemd calls. A
                // transient unit can finish and be collected between them, in
                // which case `stop` returns "unit not loaded" even though the
                // state we need has already been reached. Re-check before
                // treating the stop status as a launch failure.
                let output = Command::new("systemctl")
                    .args(["--user", "show", unit, "--property=LoadState"])
                    .output()
                    .await
                    .with_context(|| {
                        format!("rechecking transient worker unit {unit} after stop")
                    })?;
                let fields = String::from_utf8_lossy(&output.stdout);
                let load_state = systemd_show_value(&fields, "LoadState").unwrap_or_default();
                if transient_unit_collected(&load_state) {
                    return Ok(());
                }
                anyhow::bail!("systemctl stop {unit} exited {status} (LoadState={load_state})");
            }
            stopped_orphan = true;
            continue;
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!(
                "transient worker unit {unit} was not collected (LoadState={load_state}, ActiveState={active_state})"
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn transient_unit_collected(load_state: &str) -> bool {
    // A failed `systemctl show` may mean the user bus itself is unavailable,
    // not that this unit has been collected. Deletion callers need an
    // affirmative systemd state instead of inferring owner exit from an error.
    load_state == "not-found"
}

fn systemd_show_value(output: &str, key: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.split_once('=').filter(|(name, _)| *name == key))
        .map(|(_, value)| value.trim().to_owned())
}

/// `systemctl is-active` reports a unit that has no process: unloaded units
/// read as `inactive`. Transitional or unknown states keep extreme recovery.
fn worker_unit_gone(is_active: &str) -> bool {
    matches!(is_active.trim(), "inactive" | "failed")
}

fn worker_unit_name(socket: &Path, session_id: &str) -> String {
    use sha2::Digest as _;

    let namespace = format!(
        "{:x}",
        sha2::Sha256::digest(socket.as_os_str().as_encoded_bytes())
    );
    let safe: String = session_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    format!("cowboy-worker-{}-{safe}", &namespace[..12])
}

fn worker_command_id(command: &WorkerCommand) -> Option<&str> {
    match command {
        WorkerCommand::CancelTurn { command_id, .. }
        | WorkerCommand::Steer { command_id, .. }
        | WorkerCommand::Prompt { command_id, .. }
        | WorkerCommand::Cancel { command_id }
        | WorkerCommand::BtwAsk { command_id, .. }
        | WorkerCommand::BtwCancel { command_id, .. }
        | WorkerCommand::BtwDiscard { command_id, .. }
        | WorkerCommand::CancelSubagent { command_id, .. }
        | WorkerCommand::CancelAcpTerminal { command_id, .. }
        | WorkerCommand::Permission { command_id, .. }
        | WorkerCommand::SetConfigOption { command_id, .. }
        | WorkerCommand::Stop { command_id } => Some(command_id),
        WorkerCommand::DrainCrashed { command_id, .. } => Some(command_id.as_str()),
        WorkerCommand::Drain | WorkerCommand::WrapUpHint { .. } => None,
    }
}

#[cfg(test)]
async fn run(args: MachineBrokerArgs) -> Result<()> {
    run_broker(args, None, None, None, DurableStateView::default()).await
}

/// Default production builds stay read-only. The dedicated writer build must
/// pass its component owner's exact selection and reader-floor admission.
pub async fn run_with_deletion_reader(
    browsers: Arc<crate::machine_browser::BrowserManager>,
    args: MachineBrokerArgs,
    path: PathBuf,
    cleanup_path: PathBuf,
    incarnation_path: PathBuf,
    owner: deletions::Owner,
    durable_state: (DurableStateView, crate::managed_calls::host::ReadStops),
) -> Result<()> {
    let writer_enabled =
        crate::session_deletion_admission::owner_writer::admitted(&path, &owner.machine_id)
            .context("admitting component Session deletion writer")?;
    let runtime_cleanup = args
        .call_context_root
        .as_ref()
        .and_then(|root| runtime_cleanup::RuntimeCleanup::new(root, &owner));
    let cleanup_owner = owner.clone();
    let incarnation_owner = owner.clone();
    // Both writers are admitted before any durable namespace is opened, so a
    // refusal leaves every namespace exactly as it was.
    let incarnation_writer_enabled = writer_enabled
        && crate::session_deletion_admission::owner_writer::admitted_dataset(
            crate::session_deletion_admission::owner_writer::Dataset::Incarnation,
            &incarnation_path,
            &incarnation_owner.machine_id,
        )
        .context("admitting component Session incarnation writer")?;
    let journal =
        tokio::task::spawn_blocking(move || deletions::Journal::open(&path, owner, writer_enabled))
            .await
            .context("joining Session deletion reader open")??;
    tracing::info!(
        deleted_sessions = journal.deleted().len(),
        writer_enabled,
        "Session deletion journal reader ready"
    );
    // Every build reads and validates the incarnation namespace and refuses to
    // start on invalid state, like the deletion journal. Only the dedicated
    // writer build behind the incarnation floor, and only together with an
    // admitted deletion writer, may write it (admitted above, before any
    // namespace was opened).
    let incarnations = tokio::task::spawn_blocking(move || {
        incarnations::Store::open(
            &incarnation_path,
            &incarnation_owner,
            incarnation_writer_enabled,
        )
    })
    .await
    .context("joining Session incarnation open")?
    .context("opening Session incarnation namespace")?;
    tracing::info!(
        incarnations = incarnations.len(),
        writer_enabled = incarnation_writer_enabled,
        "Session incarnation namespace ready"
    );
    // Cleanup effects resume from durable state only on a Machine already
    // admitted to write terminal deletions. The advisory namespace can never
    // keep the resident Machine from starting.
    let continuations = if writer_enabled {
        match tokio::task::spawn_blocking(move || {
            cleanups::Store::open(&cleanup_path, cleanup_owner)
        })
        .await
        .context("joining cleanup continuation open")
        {
            Ok(Ok(store)) => {
                tracing::info!(
                    pending = store.pending().len(),
                    "durable Session cleanup continuations ready"
                );
                Some(store)
            }
            Ok(Err(error)) | Err(error) => {
                tracing::warn!(%error, "durable Session cleanup continuations unavailable");
                None
            }
        }
    } else {
        None
    };
    run_broker_with_runtime_cleanup(
        args,
        Some(journal),
        continuations,
        Some(incarnations),
        runtime_cleanup,
        Some(browsers),
        durable_state,
    )
    .await
}

#[cfg(test)]
async fn run_broker(
    args: MachineBrokerArgs,
    journal: Option<deletions::Journal>,
    continuations: Option<cleanups::Store>,
    incarnations: Option<incarnations::Store>,
    durable_state: DurableStateView,
) -> Result<()> {
    run_broker_with_runtime_cleanup(
        args,
        journal,
        continuations,
        incarnations,
        None,
        None,
        (durable_state, Default::default()),
    )
    .await
}

async fn run_broker_with_runtime_cleanup(
    args: MachineBrokerArgs,
    journal: Option<deletions::Journal>,
    continuations: Option<cleanups::Store>,
    incarnations: Option<incarnations::Store>,
    runtime_cleanup: Option<runtime_cleanup::RuntimeCleanup>,
    browsers: Option<Arc<crate::machine_browser::BrowserManager>>,
    (durable_state, read_stops): (DurableStateView, crate::managed_calls::host::ReadStops),
) -> Result<()> {
    let providers = Arc::clone(&args.provider_store);
    let account_stops = tokio::task::spawn_blocking(move || providers.account_stops())
        .await
        .context("joining account stop recovery read")??;
    let mut broker = Broker::new(args);
    broker.read_stops = read_stops;
    broker.runtime_cleanup = runtime_cleanup;
    broker.browsers = browsers;
    let broker = Arc::new(broker);
    if let Some(host_ipv4_only) = broker.args.host_ipv4_only_egress.as_ref() {
        match host_ipv4_only::verify_host_cgroup_ipv4_only(host_ipv4_only).await {
            Ok(slice_unit) => {
                tracing::info!(
                    slice = %slice_unit,
                    systemctl = %host_ipv4_only.systemctl_path.display(),
                    "verified host cgroup IPv6 firewall for colocated direct-native ipv4_only_v1 workers"
                );
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    systemctl = %host_ipv4_only.systemctl_path.display(),
                    "host cgroup IPv6 firewall check failed at startup; colocated ipv4_only_v1 workers will fall back to unit RestrictAddressFamilies="
                );
            }
        }
    }
    let inherited = inherited_systemd_listener()?;
    let custody = broker.establish_direct_custody(inherited.is_some());
    durable_state.attach(&broker);
    broker.watch_provider_custody(durable_state.clone()).await?;
    if let Some(store) = incarnations {
        *broker.incarnations.lock() = Some(store);
    }
    if let Some(journal) = journal {
        broker.attach_deletion_journal(journal);
    }
    if let Some(store) = continuations {
        broker.attach_cleanup_continuations(store);
        broker.resume_cleanup_continuations();
    }
    broker.resume_deleted_runtime_cleanup();
    let listener = match inherited {
        Some(listener) => listener,
        None => bind_runtime_listener(&broker.args.socket).await?,
    };
    broker.complete_direct_custody(custody);
    // A cancelled server must not retain the durable namespace's owner lock
    // through an orphaned monitor task.
    let _monitor = BrokerMonitor(tokio::spawn(monitor_workers(Arc::clone(&broker))));
    let beat = Arc::clone(&broker);
    let _pauses = BrokerMonitor(tokio::spawn(async move { beat.pauses.run().await }));
    let sampler = Arc::clone(&broker);
    let _liveness = BrokerMonitor(tokio::spawn(async move { sampler.liveness.run().await }));
    let _admission_recovery = BrokerMonitor(tokio::spawn(account_unit::reconcile_admissions(
        Arc::clone(&broker),
    )));
    let _account_recovery = BrokerMonitor(tokio::spawn(recover_account_stops(
        Arc::clone(&broker),
        account_stops,
    )));
    accept_runtime_peers(broker.args.socket.clone(), listener, broker).await
}

async fn recover_account_stops(
    broker: Arc<Broker>,
    stops: Vec<(
        crate::provider_account::SessionAgentKey,
        crate::provider_account::ProviderAccountId,
    )>,
) {
    let stopping = Arc::clone(&broker);
    recover_account_stops_with(broker, stops, move |session| {
        let stopping = Arc::clone(&stopping);
        async move { stopping.force_recycle_failed_start(&session).await }
    })
    .await;
}

async fn recover_account_stops_with<F, Fut>(
    broker: Arc<Broker>,
    stops: Vec<(
        crate::provider_account::SessionAgentKey,
        crate::provider_account::ProviderAccountId,
    )>,
    mut stop: F,
) where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    if stops.is_empty() {
        return;
    }
    let mut pending: VecDeque<_> = stops.into();
    while let Some((key, account)) = pending.pop_front() {
        let session = key.session_id().to_owned();
        let gate = broker.session_lifecycle_gate(&session);
        let guard = gate.lock().await;
        match broker.args.provider_store.current_agent_key(&session) {
            Ok(current) if current != key => continue,
            Ok(_) => {}
            Err(error) => {
                tracing::error!(%session, %error, "account stop recovery agent unconfirmed");
                return;
            }
        }
        if !broker
            .args
            .provider_store
            .account_stop_matches(&session, &account)
            .unwrap_or(false)
        {
            tracing::error!(
                session,
                "account stop recovery evidence is unavailable; no process effect attempted"
            );
            return;
        }
        broker.cancelled_sessions.lock().insert(session.clone());
        broker
            .account_quiesced_sessions
            .lock()
            .insert(session.clone());
        if broker.args.spawn_mode == SpawnMode::Direct
            && !broker.direct_account_stop_recoverable(&session, &account)
        {
            tracing::error!(
                session,
                "durable account stop lacks recoverable Direct ownership"
            );
            continue;
        }
        let stopped = stop(session.clone()).await;
        if stopped {
            broker.clear_pending_commands_and_retire_unhanded(&session);
            tracing::info!(
                session,
                "durable account stop recovered; credentials and stop intent retained"
            );
        } else {
            pending.push_back((key, account));
        }
        drop(guard);
        if !stopped && !pending.is_empty() {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}

struct BrokerMonitor(tokio::task::JoinHandle<()>);

impl Drop for BrokerMonitor {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn bind_runtime_listener(socket: &Path) -> Result<UnixListener> {
    if let Some(parent) = socket.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("creating runtime socket dir {}", parent.display()))?;
    }
    remove_stale_socket(socket).await?;
    let listener = UnixListener::bind(socket)
        .with_context(|| format!("binding Machine broker socket {}", socket.display()))?;
    tracing::info!(socket = %socket.display(), "cowboy Machine broker listening");
    Ok(listener)
}

async fn accept_runtime_peers(
    socket: PathBuf,
    listener: UnixListener,
    broker: Arc<Broker>,
) -> Result<()> {
    loop {
        let (stream, _) = listener.accept().await.context("accepting runtime peer")?;
        let broker = Arc::clone(&broker);
        tokio::spawn(async move {
            if let Err(error) = handle_peer(broker, stream).await {
                tracing::warn!(%error, "Machine runtime peer disconnected with error");
            }
        });
        tracing::trace!(socket = %socket.display(), "accepted Machine runtime peer");
    }
}

/// Adopt fd 3 when launched by a systemd `.socket` unit. Socket ownership then
/// stays outside Machine broker, so connections queue while the broker binary rolls.
#[allow(
    unsafe_code,
    reason = "systemd transfers ownership of the inherited socket descriptor"
)]
fn inherited_systemd_listener() -> Result<Option<UnixListener>> {
    let listen_pid = std::env::var("LISTEN_PID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let listen_fds = std::env::var("LISTEN_FDS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    if listen_pid != Some(std::process::id()) || listen_fds == 0 {
        return Ok(None);
    }
    if listen_fds != 1 {
        anyhow::bail!("expected exactly one systemd socket, received {listen_fds}");
    }
    // SAFETY: systemd's socket-activation contract assigns the first inherited
    // descriptor to fd 3 and transfers ownership to this process.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(3) };
    listener
        .set_nonblocking(true)
        .context("setting inherited Machine broker socket nonblocking")?;
    UnixListener::from_std(listener)
        .map(Some)
        .context("adopting inherited Machine broker socket")
}

async fn monitor_workers(broker: Arc<Broker>) {
    let mut interval = tokio::time::interval(WORKER_MONITOR_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let sweep = broker.take_stale_workers(
            WORKER_HEARTBEAT_TIMEOUT,
            heartbeat_sweep::DEFERRED_ISOLATION_LIMIT,
        );
        sweep.log_deferred();
        for (session_id, peer, detail) in sweep.isolated {
            tracing::error!(
                session = %session_id,
                generation = %peer.snapshot.generation,
                %detail,
                "worker heartbeat timed out; isolating affected session"
            );
            let _ = peer.tx.send(Frame::WorkerCommand {
                session_id: session_id.clone(),
                command: WorkerCommand::Stop {
                    command_id: format!("heartbeat-timeout-{session_id}"),
                },
            });
            if broker.args.spawn_mode == SpawnMode::SystemdUser {
                let stop = Command::new("systemctl")
                    .args([
                        "--user",
                        "stop",
                        &worker_unit_name(&broker.args.socket, &session_id),
                    ])
                    .status();
                match tokio::time::timeout(Duration::from_secs(10), stop).await {
                    Ok(Ok(status)) if status.success() => {}
                    Ok(Ok(status)) => {
                        tracing::warn!(session = %session_id, %status, "stopping stale worker failed")
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(session = %session_id, %error, "stopping stale worker failed")
                    }
                    Err(_) => {
                        tracing::warn!(session = %session_id, "stopping stale worker timed out")
                    }
                }
            } else {
                // A stale direct worker may no longer service IPC even though
                // its process (or Provider descendants) is still live.
                broker.arm_direct_worker_stop(&session_id);
            }
            broker
                .worker_disconnected(session_id, peer, Some(detail))
                .await;
        }
    }
}

async fn remove_stale_socket(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("removing stale socket {}", path.display()))
        }
    }
}

async fn handle_peer(broker: Arc<Broker>, stream: UnixStream) -> Result<()> {
    let connection_id = broker.next_connection.fetch_add(1, Ordering::Relaxed);
    let (mut reader, mut writer) = stream.into_split();
    let Some(hello) = post_edit::read_and_negotiate_hello(&mut reader, &mut writer).await? else {
        return Ok(());
    };
    let protocol = hello.protocol;
    match hello.role {
        PeerRole::Core => {
            return post_edit::run_core_peer(broker, hello, reader, writer).await;
        }
        PeerRole::Worker => {
            let (tx, hint_tx, diag_reply_tx, writer_task) = post_edit::start_worker_writer(writer);
            let session_id = hello
                .session_id
                .ok_or_else(|| anyhow::anyhow!("worker hello missing session"))?;
            let epoch = hello
                .worker_epoch
                .ok_or_else(|| anyhow::anyhow!("worker hello missing epoch"))?;
            let generation = hello.generation.unwrap_or_else(|| "unknown".to_owned());
            let (executable, fallback_for) = (hello.executable, hello.fallback_for);
            // A retained worker may silently discard additive launch fields.
            // Refuse it before it can acquire ownership of a named subscription.
            let minimum_protocol = broker
                .sessions
                .lock()
                .get(&session_id)
                .map_or(MIN_PROTOCOL_VERSION, StartSession::minimum_protocol);
            if protocol < minimum_protocol {
                let _ = tx.send(Frame::Reject {
                    reason: "worker protocol does not support the session's launch identity"
                        .to_owned(),
                });
                drop(tx);
                let _ = writer_task.await;
                return Ok(());
            }
            let resumed_drain = if let Some(drain_cmd_id) = hello.accepted_crashed_drain.clone()
                && protocol >= crate::runtime_wire::CRASHED_WORKER_DRAIN_RUNTIME_PROTOCOL_VERSION
            {
                Some((
                    drain_cmd_id,
                    broker.resolve_durable_launch_for_drain(&session_id).await,
                ))
            } else {
                None
            };
            let peer_pid = reader.as_ref().peer_cred().ok().and_then(|peer| peer.pid());
            let peer_pid_u32 = peer_pid.and_then(|pid| u32::try_from(pid).ok());
            let lifecycle = broker.session_lifecycle_gate(&session_id);
            let lifecycle_guard = lifecycle.lock().await;
            let ownership = broker
                .adopt_agent_registration(&session_id, &epoch, peer_pid_u32)
                .await;
            let registered = ownership.and_then(|()| {
                broker.register_worker_inner(
                    WorkerRegistration {
                        session_id: session_id.clone(),
                        epoch: epoch.clone(),
                        generation: generation.clone(),
                        executable,
                        fallback_for,
                        connection_id,
                        tx: tx.clone(),
                    },
                    false,
                    resumed_drain,
                    hello.reports_worker_pins,
                )
            });
            drop(lifecycle_guard);
            if let Err(error) = registered {
                let _ = tx.send(Frame::Reject {
                    reason: error.to_string(),
                });
                drop(tx);
                let _ = writer_task.await;
                return Ok(());
            }
            let unit = (broker.args.spawn_mode == SpawnMode::SystemdUser)
                .then(|| worker_unit_name(&broker.args.socket, &session_id));
            broker
                .observe_worker_floor(&session_id, connection_id, peer_pid_u32)
                .await;
            let observed =
                broker
                    .liveness
                    .connect(&session_id, connection_id, &epoch, unit, peer_pid_u32);
            let fd = reader.as_ref().as_fd();
            broker.attach_worker_wrap_up(
                &session_id,
                connection_id,
                protocol,
                hint_tx,
                diag_reply_tx,
            );
            broker.attach_worker_receive_probe(
                &session_id,
                connection_id,
                fd,
                Some(Arc::clone(&observed)),
            );
            let lease = broker
                .controller
                .lock()
                .as_ref()
                .map_or(0, |controller| controller.lease);
            let _ = tx.send(Frame::Welcome {
                protocol,
                controller_epoch: lease,
                workers: Vec::new(),
            });
            let draining = broker.mark_worker_welcomed(&session_id, connection_id);
            if draining {
                broker.route_worker(&session_id, WorkerCommand::Drain);
            }
            broker.replay_pending_crashed_drain(&session_id, connection_id);
            broker.arm_crashed_drain_deadline_if_active(&session_id, &epoch, connection_id);
            broker.flush_pending(&session_id);
            let worker_result = handle_worker(
                Arc::clone(&broker),
                connection_id,
                &session_id,
                &epoch,
                &mut reader,
                &observed,
            )
            .await;
            observed.close();
            if let Some(peer) = broker.remove_worker(&session_id, connection_id) {
                broker.worker_disconnected(session_id, peer, None).await;
            }
            drop(tx);
            writer_task.abort();
            worker_result?;
        }
    }
    Ok(())
}

async fn handle_core(
    broker: Arc<Broker>,
    lease: u64,
    reader: &mut tokio::net::unix::OwnedReadHalf,
) -> Result<()> {
    // Keep lifecycle commands serialized off the frame reader so heartbeats never starve.
    let (command_tx, command_task) = wrap_up::spawn_core_command_loop(Arc::clone(&broker));

    let result = async {
        while let Some(frame) = read_frame(reader).await? {
            if broker.controller_for(lease).is_none() {
                tracing::warn!(lease, "ignoring command from fenced controller");
                continue;
            }
            match frame {
                Frame::PostEditInspectReply { reply } => {
                    post_edit::route_reply_to_live_worker(&broker, lease, *reply);
                }
                Frame::ExecutionReply { reply } => {
                    if let Some(worker) = broker.workers.lock().get(&reply.session_id)
                        && worker.epoch == reply.worker_epoch
                        && worker
                            .snapshot
                            .launch
                            .as_ref()
                            .and_then(|launch| launch.execution_binding.as_ref())
                            .and_then(|binding| binding.decode().ok())
                            .is_some_and(|binding| {
                                crate::execution_protocol::Scope::from_binding(&binding)
                                    == reply.scope
                            })
                    {
                        let _ = worker.tx.send(Frame::ExecutionReply { reply });
                    }
                }
                Frame::CoreCommand {
                    command: CoreCommand::WrapUpHint { session_id, target },
                } => broker.handle_wrap_up_hint(lease, &session_id, &target),
                Frame::CoreCommand { command } => {
                    wrap_up::enqueue_leased_core_command(&broker, lease, &command_tx, command)?;
                }
                Frame::Ack {
                    session_id,
                    worker_epoch,
                    runtime_seq,
                } => {
                    broker.acknowledge_from_controller(
                        lease,
                        session_id,
                        worker_epoch,
                        runtime_seq,
                    );
                }
                Frame::Replay {
                    session_id,
                    worker_epoch,
                    ..
                } => {
                    broker.replay_session_for_controller(
                        lease,
                        &session_id,
                        &worker_epoch,
                        Instant::now(),
                    );
                }
                Frame::Heartbeat => {
                    if let Some(tx) = broker.controller_for(lease) {
                        let _ = tx.send(Frame::Heartbeat);
                    }
                }
                other => tracing::debug!(?other, "ignoring non-core runtime frame"),
            }
        }
        Ok(())
    }
    .await;

    command_task.abort();
    let _ = command_task.await;
    result
}

tokio::task_local! {
    static COMMAND_LEASE: u64;
    static ENSURE_INGRESS_SEQ: Option<u64>;
}

fn active_command_lease() -> Option<u64> {
    COMMAND_LEASE.try_with(|lease| *lease).ok()
}

fn active_ensure_ingress_seq() -> Option<u64> {
    ENSURE_INGRESS_SEQ.try_with(|seq| *seq).ok().flatten()
}

async fn reset_session_for_lease(broker: &Arc<Broker>, session_id: &str, command_id: String) {
    if !lease_active(broker) {
        return;
    }
    let Some((session, staged_seq)) =
        broker.peek_declared_session_for_reset(session_id, &command_id)
    else {
        return;
    };
    broker
        .reset_session_inner(session, staged_seq, command_id, true)
        .await;
}

fn lease_active(broker: &Broker) -> bool {
    let Some(lease) = active_command_lease() else {
        return true;
    };
    if broker.controller_for(lease).is_some() {
        return true;
    }
    tracing::warn!(lease, "discarding stale-lease command before admission");
    false
}

async fn handle_core_command(broker: &Arc<Broker>, command: CoreCommand) {
    if !lease_active(broker) {
        return;
    }
    match command {
        CoreCommand::RecoverExecutionSession {
            mut session,
            intent,
            command_id,
        } => {
            let gate = broker.session_lifecycle_gate(&session.session_id);
            let guard = gate.lock().await;
            if let Err(error) = broker.verify_agent_declaration(&mut session) {
                broker.command_rejected(&session.session_id, command_id, error.to_string());
                return;
            }
            let valid = session
                .execution_binding
                .as_ref()
                .and_then(|b| b.decode().ok())
                .is_some_and(|b| intent.accepts(&b));
            let previous = broker.sessions.lock().get(&session.session_id).cloned();
            let (worker, worker_live) =
                broker
                    .workers
                    .lock()
                    .get(&session.session_id)
                    .map_or((None, false), |w| {
                        (
                            w.snapshot.launch.clone(),
                            !matches!(w.snapshot.state, WorkerState::Exited | WorkerState::Crashed),
                        )
                    });
            // Placement must be the recovered one everywhere; Provider identity
            // only matters for a running worker. A dormant session's retained
            // declaration may predate later Provider and auth generations.
            let placed = |old: &StartSession| {
                worker_launch::same_placement(old, &session)
                    && old
                        .execution_binding
                        .as_ref()
                        .and_then(|b| b.decode().ok())
                        .is_some_and(|b| {
                            b == intent.previous
                                || old.execution_binding == session.execution_binding
                                // An earlier lifetime of the same binding that a
                                // previous recovery could not reset: same place,
                                // older revision.
                                || (b.id == intent.previous.id
                                    && b.revision < intent.previous.revision
                                    && b.runtime == intent.previous.runtime
                                    && b.workspace == intent.previous.workspace
                                    && b.access == intent.previous.access
                                    && b.managed == intent.previous.managed)
                        })
            };
            // An exited agent keeps its worker process (and its launch) until
            // drained; only a live agent's Provider identity must match.
            let compatible = previous.iter().all(placed)
                && previous
                    .iter()
                    .all(|old| old.provider_account_id == session.provider_account_id)
                && worker.iter().all(|old| {
                    placed(old)
                        && old.provider_account_id == session.provider_account_id
                        && (!worker_live
                            || (old.provider == session.provider
                                && old.provider_version == session.provider_version
                                && old.provider_generation_digest
                                    == session.provider_generation_digest
                                && old.provider_auth_generation
                                    == session.provider_auth_generation))
                });
            if broker.permanently_deleted(&session.session_id) {
                let reason = "session was deleted; recovery was not admitted".into();
                broker.command_rejected(&session.session_id, command_id, reason);
            } else if !valid || !compatible {
                broker.command_rejected(
                    &session.session_id,
                    command_id,
                    "execution recovery identity changed".into(),
                );
            } else if worker
                .as_ref()
                .is_some_and(|old| old.execution_binding == session.execution_binding)
            {
                // A lost acknowledgement observes the replacement already
                // owned by this lifetime; never interrupts it a second time.
                broker.send_controller(Frame::CommandAck {
                    busy: None,
                    session_id: session.session_id.clone(),
                    command_id,
                    accepted: true,
                    reason: None,
                });
                let snapshot = broker
                    .workers
                    .lock()
                    .get(&session.session_id)
                    .map(|w| w.snapshot.clone());
                if let Some(snapshot) = snapshot {
                    broker.send_controller(Frame::Snapshot {
                        worker: Box::new(snapshot),
                    });
                }
            } else {
                drop(guard);
                broker.reset_session(*session, command_id).await;
            }
        }
        CoreCommand::EnsureSession { mut session } => {
            if session.generation.is_empty() {
                session.generation = broker.desired_generation.lock().clone();
            }
            broker.ensure_session(session).await;
        }
        prompt @ CoreCommand::Prompt { .. } => {
            if let Some((session_id, prompt)) = prompt.into_worker_prompt() {
                broker.route_prompt_for_optional_lease(active_command_lease(), &session_id, prompt);
            }
        }
        CoreCommand::CancelTurn {
            session_id,
            command_id,
            target,
            cmid,
        } => {
            let sent = broker.route_current_turn(
                &session_id,
                WorkerCommand::CancelTurn {
                    command_id: command_id.clone(),
                    target,
                    cmid,
                },
            );
            if !sent {
                broker.command_rejected(
                    &session_id,
                    command_id,
                    "cancellation target expired".into(),
                );
            }
        }
        CoreCommand::Steer {
            session_id,
            command_id,
            worker_epoch,
            turn_id,
            content,
            cmid,
            next_checkpoint,
        } => {
            let sent = broker.route_current_turn(
                &session_id,
                WorkerCommand::Steer {
                    command_id: command_id.clone(),
                    worker_epoch,
                    turn_id,
                    content,
                    cmid,
                    next_checkpoint,
                },
            );
            if !sent {
                broker.command_rejected(
                    &session_id,
                    command_id,
                    "current turn is unavailable".into(),
                );
            }
        }
        CoreCommand::Cancel {
            session_id,
            command_id,
        } => broker.route_worker(&session_id, WorkerCommand::Cancel { command_id }),
        cmd @ (CoreCommand::BtwAsk { .. }
        | CoreCommand::BtwCancel { .. }
        | CoreCommand::BtwDiscard { .. }) => task_controls::btw(broker, cmd),
        CoreCommand::CancelSubagent {
            session_id,
            command_id,
            subagent_session_id,
        } => task_controls::stop(
            broker,
            session_id,
            WorkerCommand::CancelSubagent {
                command_id,
                subagent_session_id,
            },
        ),
        CoreCommand::CancelAcpTerminal {
            session_id,
            command_id,
            target,
        } => task_controls::stop(
            broker,
            session_id,
            WorkerCommand::CancelAcpTerminal { command_id, target },
        ),
        CoreCommand::WrapUpHint { .. } => {}
        CoreCommand::Permission {
            session_id,
            command_id,
            request_id,
            option_id,
        } => broker.route_worker(
            &session_id,
            WorkerCommand::Permission {
                command_id,
                request_id,
                option_id,
            },
        ),
        CoreCommand::SetConfigOption {
            session_id,
            command_id,
            config_id,
            value,
        } => {
            if let Some(session) = broker.sessions.lock().get(&session_id).cloned() {
                broker.revoke_cache_protection(&session, &session_id, "agent_config_changed");
            }
            broker.route_worker(
                &session_id,
                WorkerCommand::SetConfigOption {
                    command_id,
                    config_id,
                    value,
                },
            );
        }
        CoreCommand::DrainSession { session_id, .. } => {
            let snapshot = if let Some(worker) = broker.workers.lock().get_mut(&session_id) {
                worker.snapshot.drain_requested = true;
                Some(worker.snapshot.clone())
            } else {
                None
            };
            if let Some(snapshot) = snapshot {
                broker.send_controller(Frame::Snapshot {
                    worker: Box::new(snapshot),
                });
            }
            broker.route_worker(&session_id, WorkerCommand::Drain);
        }
        CoreCommand::HibernateSession {
            session_id,
            command_id,
            expected_worker_epoch,
        } => {
            broker
                .hibernate_session(session_id, command_id, expected_worker_epoch)
                .await
        }
        CoreCommand::StopSession {
            session_id,
            command_id,
        } if command_id.starts_with("reset-") => {
            reset_session_for_lease(broker, &session_id, command_id).await;
        }
        CoreCommand::StopSession {
            session_id,
            command_id,
        } => {
            broker.handle_owner_stop(session_id, command_id).await;
        }
        cmd @ CoreCommand::DrainCrashedWorker { .. } => {
            broker.handle_drain_crashed_command(cmd).await
        }
        CoreCommand::QuiesceAccountSession {
            agent_no,
            session_id,
            command_id,
            account_id,
        } => {
            broker
                .quiesce_account_session_for_agent(session_id, command_id, account_id, agent_no)
                .await;
        }
        CoreCommand::ReadmitAccountSession {
            session,
            binding,
            command_id,
        } => {
            broker
                .handle_readmit_account_session(*session, *binding, command_id)
                .await
        }
        CoreCommand::SetDesiredGeneration {
            generation,
            worker_command,
        } => {
            broker.set_desired_generation(generation, worker_command);
        }
        CoreCommand::RollProvider {
            provider,
            account_id,
            vault_only,
        } => broker.roll_provider(&provider, account_id.as_ref(), vault_only),
    }
}

async fn handle_worker(
    broker: Arc<Broker>,
    connection_id: u64,
    session_id: &str,
    epoch: &str,
    reader: &mut tokio::net::unix::OwnedReadHalf,
    observed: &Arc<liveness::Connection>,
) -> Result<()> {
    while let Some(frame) = liveness::read_frame(reader, observed).await? {
        broker.touch_worker(session_id, connection_id);
        if !broker.worker_matches(session_id, connection_id, epoch) {
            tracing::warn!(session = session_id, %epoch, "ignoring frame from fenced worker");
            continue;
        }
        match frame {
            Frame::PostEditInspectRequest { request } => {
                post_edit::handle_worker_request(
                    &broker,
                    session_id,
                    epoch,
                    connection_id,
                    *request,
                );
            }
            Frame::ExecutionRequest { request } => {
                broker.forward_or_refuse_execution_request(
                    session_id,
                    epoch,
                    connection_id,
                    request,
                );
            }
            Frame::Snapshot { worker } if worker.session_id == session_id => {
                if !broker.update_snapshot((*worker).clone(), connection_id) {
                    continue;
                }
                let cancelled = broker.cancelled_sessions.lock();
                if cancelled.contains(session_id) {
                    continue;
                }
                let Some(mut worker) = broker.admitted_snapshot_for_peer(
                    session_id,
                    connection_id,
                    &worker.worker_epoch,
                ) else {
                    continue;
                };
                let provider = broker
                    .sessions
                    .lock()
                    .get(session_id)
                    .map_or_else(String::new, |session| session.provider.clone());
                let desired = broker.desired_generation.lock().clone();
                let rehabilitated = if worker.generation == desired
                    && matches!(
                        worker.state,
                        WorkerState::Running | WorkerState::Busy | WorkerState::Draining
                    ) {
                    broker.rehabilitate_generation(&worker.generation, &provider)
                } else {
                    Vec::new()
                };
                worker.crashed_drain_active =
                    broker.has_crashed_drain_for_epoch(session_id, &worker.worker_epoch);
                let flush_crashed_rollout =
                    worker.state == WorkerState::Crashed && worker.drain_requested;
                broker.send_controller(Frame::Snapshot {
                    worker: Box::new(worker),
                });
                drop(cancelled);
                if flush_crashed_rollout {
                    broker.flush_pending(session_id);
                }
                broker.maybe_cutover(session_id);
                for fallback_session in rehabilitated {
                    if fallback_session != session_id {
                        broker.maybe_cutover(&fallback_session);
                    }
                }
            }
            Frame::BtwEvent {
                session_id: ref id,
                worker_epoch: ref source,
                ..
            } if id == session_id && source == epoch => broker.send_controller(frame),
            Frame::WorkerEvent {
                agent_no: _,
                session_id: event_session,
                worker_epoch,
                runtime_seq,
                event,
                diagnostics,
            } if event_session == session_id && worker_epoch == epoch => {
                broker.handle_worker_event(
                    session_id,
                    connection_id,
                    event_session,
                    worker_epoch,
                    runtime_seq,
                    event,
                    diagnostics,
                );
            }
            frame @ (Frame::CrashedDrainCompleted { .. } | Frame::CrashedDrainAborted { .. }) => {
                broker
                    .handle_crashed_drain_worker_frame(session_id, epoch, connection_id, frame)
                    .await;
            }
            Frame::CommandAck { .. } => {
                broker.handle_worker_command_ack(epoch, connection_id, frame);
            }
            Frame::Heartbeat => observed.heartbeat(),
            other => tracing::debug!(?other, "ignoring non-worker runtime frame"),
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "full"))]
pub use tests::dispatch_trace_fixture;

#[cfg(test)]
mod launch_admission_tests {
    use super::{LAUNCH_REFUSED_FOR_MEMORY, worker_generation_failure_allows_fallback};

    #[test]
    fn a_memory_refusal_never_falls_back_to_another_generation() {
        let error = anyhow::anyhow!("{LAUNCH_REFUSED_FOR_MEMORY} after waiting 60s");
        assert!(!worker_generation_failure_allows_fallback(&error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    mod account_recovery;
    mod account_refusal;
    mod deletion_process;
    mod hibernation_stop;
    mod sleep_queue;
    mod read_stops;
    mod incarnation_process;
    mod portable_launch;

    #[test]
    fn process_probe_refuses_to_treat_permission_failure_as_exit() {
        assert!(observed_group_exists(Ok(()), 2));
        assert!(!observed_group_exists(Err(rustix::io::Errno::SRCH), 2));
        for error in [
            rustix::io::Errno::PERM,
            rustix::io::Errno::INTR,
            rustix::io::Errno::INVAL,
        ] {
            assert!(observed_group_exists(Err(error), 2));
        }
        for pid in [0, 1, u32::MAX] {
            assert!(direct_worker_group_exists(pid));
        }
    }

    #[test]
    fn signal_requires_original_mapping_and_a_bounded_group() {
        let workers = Mutex::new(HashMap::new());
        for pid in [0, 1, u32::MAX] {
            assert!(
                signal_direct_worker(&workers, "stale", pid, rustix::process::Signal::KILL).is_ok()
            );
            workers.lock().insert("owned".into(), pid);
            assert!(
                signal_direct_worker(&workers, "owned", pid, rustix::process::Signal::KILL)
                    .is_err()
            );
        }
    }

    #[cfg(feature = "full")]
    pub async fn dispatch_trace_fixture(command: CoreCommand) -> WorkerCommand {
        let root = tempfile::tempdir().unwrap();
        let session = command.session_id().unwrap().to_owned();
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: root.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: root.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        // Replay while no worker exists must retain one original context.
        handle_core_command(&broker, command.clone()).await;
        handle_core_command(&broker, command).await;
        assert_eq!(broker.pending_commands.lock()[&session].len(), 1);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: session.clone(),
                epoch: "fixture-epoch".into(),
                generation: "fixture-generation".into(),
                executable: None,
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .unwrap();
        broker.flush_pending(&session);
        let frame = rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        let frame: Frame = serde_json::from_slice(&serde_json::to_vec(&frame).unwrap()).unwrap();
        let Frame::WorkerCommand { command, .. } = frame else {
            panic!("worker command");
        };
        command
    }

    pub(super) fn test_provider_store() -> Arc<crate::machine_plugins::MachinePluginStore> {
        static STORE: std::sync::OnceLock<Arc<crate::machine_plugins::MachinePluginStore>> =
            std::sync::OnceLock::new();
        Arc::clone(STORE.get_or_init(|| {
            Arc::new(
                crate::machine_plugins::MachinePluginStore::new(
                    &std::env::temp_dir().join(format!(
                        "cowboy-machine-broker-provider-test-{}",
                        std::process::id()
                    )),
                    crate::machine_protocol::Platform::Linux,
                    "x86_64".to_owned(),
                )
                .expect("test Provider store"),
            )
        }))
    }

    #[test]
    fn systemd_show_parser_keeps_load_and_active_state_distinct() {
        let output = "ActiveState=active\nLoadState=loaded\n";
        assert_eq!(
            systemd_show_value(output, "LoadState").as_deref(),
            Some("loaded")
        );
        assert_eq!(
            systemd_show_value(output, "ActiveState").as_deref(),
            Some("active")
        );
        assert_eq!(systemd_show_value(output, "SubState"), None);
    }

    #[test]
    fn collection_requires_authoritative_not_found_state() {
        assert!(!transient_unit_collected(""));
        assert!(transient_unit_collected("not-found"));
        assert!(!transient_unit_collected("loaded"));
    }

    #[test]
    fn projected_auth_rejection_never_triggers_worker_generation_fallback() {
        let auth = anyhow::anyhow!(format!(
            "{}Grok credentials expired",
            crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX
        ));
        let binary = anyhow::anyhow!("worker exited before readiness");
        let resume = anyhow::anyhow!(
            "worker sess-1 exited before readiness: agent did not complete ACP session/resume within 240s"
        );
        let missing = anyhow::anyhow!(
            "worker sess-1 exited before readiness: acp connection: Resource not found: native-thread: {{\"uri\":\"native-thread\"}}"
        );

        assert!(!worker_generation_failure_allows_fallback(&auth));
        assert!(worker_generation_failure_allows_fallback(&binary));
        assert!(!worker_generation_failure_allows_fallback(&resume));
        assert!(!worker_generation_failure_allows_fallback(&missing));
    }

    #[test]
    fn session_context_environment_accepts_only_known_provider_budgets() {
        let mut session = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "s".to_owned(),
            provider: "claude-deepseek".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: Some(830_000),
            auto_compact_token_limit: Some(819_200),
            cache_protection: Some(true),
            generation: "gen-1".to_owned(),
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
        };
        let mut configuration = cowboy_provider_sdk::ConfigurationBehavior::AnthropicGatewayV1;
        assert_eq!(
            session_context_environment(&session, &configuration).expect("known Claude budget"),
            vec![
                (
                    crate::deepseek_context::SESSION_CONTEXT_WINDOW_ENV,
                    "830000".to_owned(),
                ),
                (
                    crate::deepseek_context::SESSION_AUTO_COMPACT_TOKEN_LIMIT_ENV,
                    "819200".to_owned(),
                ),
                (crate::deepseek_cache::SESSION_POLICY_ENV, "auto".to_owned(),),
            ]
        );

        session.auto_compact_token_limit = Some(830_000);
        assert!(session_context_environment(&session, &configuration).is_err());
        session.provider = "claude-code".to_owned();
        configuration = cowboy_provider_sdk::ConfigurationBehavior::PortableV1;
        assert!(session_context_environment(&session, &configuration).is_err());

        session.provider = "codex-deepseek".to_owned();
        configuration = cowboy_provider_sdk::ConfigurationBehavior::OpenaiGatewayV1;
        session.context_window = None;
        session.auto_compact_token_limit = None;
        session.cache_protection = Some(false);
        assert_eq!(
            session_context_environment(&session, &configuration).expect("known cache policy"),
            vec![(crate::deepseek_cache::SESSION_POLICY_ENV, "off".to_owned(),)]
        );

        session.cache_protection = None;
        assert_eq!(
            session_context_environment(&session, &configuration).expect("legacy cache policy"),
            vec![(crate::deepseek_cache::SESSION_POLICY_ENV, "off".to_owned(),)]
        );

        session.provider = "codex".to_owned();
        configuration = cowboy_provider_sdk::ConfigurationBehavior::PortableV1;
        assert!(
            session_context_environment(&session, &configuration)
                .expect("unrelated legacy session")
                .is_empty()
        );

        session.provider = "grok".to_owned();
        assert!(
            session_context_environment(&session, &configuration)
                .expect("Provider runtime owns workspace-trust projection")
                .is_empty()
        );
    }
    use crate::runtime_wire::{RuntimeEvent, WorkerState};

    fn test_socket() -> PathBuf {
        std::env::temp_dir().join(format!(
            "cowboy-machine-broker-test-{}-{}.sock",
            std::process::id(),
            broker_nonce()
        ))
    }

    fn broker_nonce() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    }

    async fn connect_peer(
        socket: &Path,
        role: PeerRole,
        session_id: Option<&str>,
        epoch: Option<&str>,
    ) -> (
        tokio::net::unix::OwnedReadHalf,
        tokio::net::unix::OwnedWriteHalf,
        Frame,
    ) {
        let stream = UnixStream::connect(socket).await.expect("connect peer");
        let (mut reader, mut writer) = stream.into_split();
        write_frame(
            &mut writer,
            &Frame::Hello {
                role,
                min_protocol: PROTOCOL_VERSION,
                max_protocol: PROTOCOL_VERSION,
                build: "test".to_owned(),
                session_id: session_id.map(str::to_owned),
                worker_epoch: epoch.map(str::to_owned),
                generation: Some("gen-1".to_owned()),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                outer_machine_protocol: None,
                post_edit_http: false,
                accepted_crashed_drain: None,
                reports_worker_pins: false,
            },
        )
        .await
        .expect("write hello");
        let welcome = read_frame(&mut reader)
            .await
            .expect("read welcome")
            .expect("welcome frame");
        (reader, writer, welcome)
    }

    #[tokio::test]
    async fn core_heartbeat_is_not_blocked_by_a_long_reset_command() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker.sessions.lock().insert(
            "sess-heartbeat-reset".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-heartbeat-reset".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/tmp".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
        broker
            .launching
            .lock()
            .insert("sess-heartbeat-reset".to_owned());

        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        let lease = broker.install_controller(controller_tx);
        let (mut controller, broker_stream) = UnixStream::pair().expect("core socket pair");
        let (mut broker_reader, _broker_writer) = broker_stream.into_split();
        let core_task = tokio::spawn(async move {
            handle_core(Arc::clone(&broker), lease, &mut broker_reader).await
        });

        write_frame(
            &mut controller,
            &Frame::CoreCommand {
                command: CoreCommand::StopSession {
                    session_id: "sess-heartbeat-reset".to_owned(),
                    command_id: "reset-heartbeat".to_owned(),
                },
            },
        )
        .await
        .expect("send long reset command");
        write_frame(&mut controller, &Frame::Heartbeat)
            .await
            .expect("send heartbeat");

        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(100), controller_rx.recv())
                .await
                .expect("heartbeat response timeout")
                .expect("controller response"),
            Frame::Heartbeat
        ));

        drop(controller);
        tokio::time::timeout(Duration::from_secs(1), core_task)
            .await
            .expect("core reader shutdown timeout")
            .expect("core reader task")
            .expect("core reader result");
    }

    fn reset_fixture(session_id: &str, ready_timeout: Duration) -> Arc<Broker> {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: ready_timeout,
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker.sessions.lock().insert(
            session_id.to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: session_id.to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/tmp".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
        // An old launch is still in flight, so the reset has to wait for it.
        broker.launching.lock().insert(session_id.to_owned());
        broker
    }

    /// A controller disconnect used to abort the reset after it fenced the
    /// session and dropped its metadata, wedging it until Machine restarted:
    /// every later launch read "session was deleted" and every later reset
    /// "reset session metadata was not declared".
    #[tokio::test]
    async fn controller_disconnect_cannot_strand_a_reset_halfway() {
        let session_id = "sess-disconnect-reset";
        let broker = reset_fixture(session_id, Duration::from_secs(5));
        let (controller_tx, _controller_rx) = mpsc::unbounded_channel();
        let lease = broker.install_controller(controller_tx);
        let (mut controller, broker_stream) = UnixStream::pair().expect("core socket pair");
        let (mut broker_reader, _broker_writer) = broker_stream.into_split();
        let core_broker = Arc::clone(&broker);
        let core_task =
            tokio::spawn(async move { handle_core(core_broker, lease, &mut broker_reader).await });
        write_frame(
            &mut controller,
            &Frame::CoreCommand {
                command: CoreCommand::StopSession {
                    session_id: session_id.to_owned(),
                    command_id: "reset-disconnect".to_owned(),
                },
            },
        )
        .await
        .expect("send reset");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while !broker.resetting_sessions.lock().contains_key(session_id) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "reset never started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(controller);
        tokio::time::timeout(Duration::from_secs(1), core_task)
            .await
            .expect("core reader shutdown timeout")
            .expect("core reader task")
            .expect("core reader result");

        // The old launch stops after the controller went away.
        broker.launching.lock().remove(session_id);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while broker.resetting_sessions.lock().contains_key(session_id) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "reset never finished"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!broker.cancelled_sessions.lock().contains(session_id));
        assert!(broker.sessions.lock().contains_key(session_id));
    }

    #[tokio::test]
    async fn a_full_core_queue_refuses_the_overflow_and_keeps_the_controller() {
        let session_id = "sess-full-queue";
        let broker = reset_fixture(session_id, Duration::from_secs(5));
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        let lease = broker.install_controller(controller_tx);
        let (mut controller, broker_stream) = UnixStream::pair().expect("core socket pair");
        let (mut broker_reader, _broker_writer) = broker_stream.into_split();
        let core_broker = Arc::clone(&broker);
        let core_task =
            tokio::spawn(async move { handle_core(core_broker, lease, &mut broker_reader).await });
        // The reset waits for the stuck launch, so nothing below is consumed.
        write_frame(
            &mut controller,
            &Frame::CoreCommand {
                command: CoreCommand::StopSession {
                    session_id: session_id.to_owned(),
                    command_id: "reset-blocking".to_owned(),
                },
            },
        )
        .await
        .expect("send reset");
        let overflow = 8;
        for index in 0..=CORE_COMMAND_QUEUE_CAPACITY + overflow {
            write_frame(
                &mut controller,
                &Frame::CoreCommand {
                    command: CoreCommand::Cancel {
                        session_id: session_id.to_owned(),
                        command_id: format!("cancel-{index}"),
                    },
                },
            )
            .await
            .expect("send cancel");
        }
        write_frame(&mut controller, &Frame::Heartbeat)
            .await
            .expect("send heartbeat");

        let mut refused = 0;
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(2), controller_rx.recv())
                .await
                .expect("controller response timeout")
                .expect("controller response");
            match frame {
                Frame::CommandAck {
                    accepted: false,
                    reason: Some(reason),
                    ..
                } if reason.contains("busy") => refused += 1,
                Frame::Heartbeat => break,
                _ => {}
            }
        }
        assert!(refused >= overflow, "{refused}");
        assert!(!core_task.is_finished(), "the controller stays connected");
        drop(controller);
        broker.launching.lock().remove(session_id);
        tokio::time::timeout(Duration::from_secs(1), core_task)
            .await
            .expect("core reader shutdown timeout")
            .expect("core reader task")
            .expect("core reader result");
    }

    #[tokio::test]
    async fn a_reset_refused_for_a_stuck_launch_keeps_the_session_resettable() {
        let session_id = "sess-stuck-launch";
        let broker = reset_fixture(session_id, Duration::from_millis(100));
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: session_id.to_owned(),
                command_id: "reset-stuck".to_owned(),
            },
        )
        .await;
        // The stale launch stays fenced, but the declaration survives so the
        // next reset can still replace it.
        assert!(broker.cancelled_sessions.lock().contains(session_id));
        assert!(broker.sessions.lock().contains_key(session_id));

        broker.launching.lock().remove(session_id);
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: session_id.to_owned(),
                command_id: "reset-retry".to_owned(),
            },
        )
        .await;
        assert!(!broker.cancelled_sessions.lock().contains(session_id));
        assert!(broker.sessions.lock().contains_key(session_id));
    }

    #[test]
    fn only_settled_unit_states_skip_extreme_recovery() {
        assert!(worker_unit_gone("inactive\n"));
        assert!(worker_unit_gone("failed\n"));
        for state in [
            "active\n",
            "activating\n",
            "deactivating\n",
            "reloading\n",
            "",
        ] {
            assert!(!worker_unit_gone(state), "{state:?}");
        }
    }

    #[test]
    fn unit_names_are_safe_and_stable() {
        let first = worker_unit_name(Path::new("/service-a/run.sock"), "sess-123");
        let second = worker_unit_name(Path::new("/service-b/run.sock"), "sess-123");
        assert!(first.starts_with("cowboy-worker-"));
        assert!(first.ends_with("-sess-123"));
        assert_ne!(first, second);
        assert!(
            worker_unit_name(Path::new("/service-a/run.sock"), "weird/id").ends_with("-weird_id")
        );
    }

    #[tokio::test]
    async fn worker_exit_fails_launch_without_waiting_for_readiness_timeout() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let session = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-fast-failure".to_owned(),
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/tmp".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".to_owned(),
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
        };

        let broker = Arc::new(broker);
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            broker.spawn_and_wait_ready(&session),
        )
        .await
        .expect("worker exit must beat the readiness timeout")
        .expect_err("exited worker must fail launch");

        assert!(
            error.to_string().contains("exited before readiness"),
            "unexpected launch error: {error:#}"
        );
        assert!(!error.to_string().contains("did not become ready"));
    }

    #[test]
    fn generation_rollout_drains_then_stops_only_an_idle_worker() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-1".to_owned(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .expect("register worker");
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut("sess-1").expect("worker");
            worker.snapshot.state = WorkerState::Busy;
            worker.snapshot.background_tasks = Some(0);
            worker.snapshot.current_turn_id = Some("turn-1".to_owned());
        }
        broker.set_desired_generation("gen-2".to_owned(), Some("/bin/false".to_owned()));
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Drain,
                ..
            })
        ));
        let prompt = WorkerCommand::Prompt {
            trace: None,
            command_id: "prompt-during-drain".to_owned(),
            turn_id: "turn-2".to_owned(),
            content: vec![serde_json::json!({"type": "text", "text": "next"})],
            cmid: None,
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        };
        broker.route_prompt("sess-1", prompt.clone());
        broker.route_prompt("sess-1", prompt);
        assert!(
            rx.try_recv().is_err(),
            "draining worker must not receive a new prompt"
        );
        assert_eq!(
            broker
                .pending_commands
                .lock()
                .get("sess-1")
                .map(VecDeque::len),
            Some(1),
            "controller retries must not duplicate a held prompt"
        );
        broker.maybe_cutover("sess-1");
        assert!(rx.try_recv().is_err(), "busy worker must not be stopped");

        broker.update_from_event(
            "sess-1",
            1,
            2,
            &RuntimeEvent::TurnEnded {
                usage: None,
                turn_id: "turn-1".to_owned(),
                stop_reason: "end_turn".to_owned(),
            },
        );
        broker.update_from_event(
            "sess-1",
            1,
            3,
            &RuntimeEvent::Status {
                state: WorkerState::Draining,
                detail: None,
            },
        );
        broker.maybe_cutover("sess-1");
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Stop { .. },
                ..
            })
        ));
        assert_eq!(
            broker.replacing.lock().get("sess-1").map(String::as_str),
            Some("gen-1")
        );
    }

    #[test]
    fn disconnected_controller_does_not_leave_unhanded_prompt_in_welcome() {
        let (broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let (tx, _rx) = mpsc::unbounded_channel();
        let lease = broker.install_controller(tx);
        *broker.desired_generation.lock() = "gen-2".into();
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .snapshot
            .drain_requested = true;
        broker.route_prompt(
            "sess-1",
            WorkerCommand::Prompt {
                command_id: "held".into(),
                turn_id: "next".into(),
                content: vec![],
                cmid: None,
                expected_worker_epoch: None,
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert_eq!(broker.snapshots()[0].pending_prompt_count, 1);
        broker.remove_controller(lease);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.attach_controller(PROTOCOL_VERSION, &tx);
        assert!(matches!(rx.try_recv(), Ok(Frame::Welcome { workers, .. })
            if workers.iter().all(|w| w.pending_prompt_count == 0)));
        assert!(broker.pending_commands.lock().get("sess-1").is_none());
    }

    #[test]
    fn provider_rollout_drains_and_replaces_matching_idle_workers() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        broker.sessions.lock().insert(
            "sess-1".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-1".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: Some("agent-1".to_owned()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-1".to_owned(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .expect("register worker");
        {
            let mut workers = broker.workers.lock();
            let snapshot = &mut workers.get_mut("sess-1").unwrap().snapshot;
            snapshot.state = WorkerState::Running;
            snapshot.background_tasks = Some(0);
        }

        let account =
            crate::provider_account::ProviderAccountId::try_from(uuid::Uuid::new_v4().to_string())
                .unwrap();
        broker
            .sessions
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .provider_account_id = account.clone();
        broker.roll_provider(
            "codex",
            Some(&crate::provider_account::ProviderAccountId::default()),
            false,
        );
        assert!(
            rx.try_recv().is_err(),
            "legacy login must not recycle a named account"
        );
        let other = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        broker.roll_provider("codex", Some(&other), false);
        assert!(
            rx.try_recv().is_err(),
            "another account must not recycle this worker"
        );
        broker.roll_provider("codex", Some(&account), false);

        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Drain,
                ..
            })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Stop { .. },
                ..
            })
        ));
        assert_eq!(
            broker.replacing.lock().get("sess-1").map(String::as_str),
            Some("gen-1")
        );
    }

    /// Roll an idle worker whose runtime events are `events` and return the
    /// native thread its replacement launch would resume.
    async fn provider_roll_resume_after(events: &[RuntimeEvent]) -> Option<String> {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker.sessions.lock().insert(
            "sess-1".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-1".to_owned(),
                provider: "claude-code".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-1".to_owned(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .expect("register worker");
        for (seq, event) in (1..).zip(events) {
            broker.update_from_event("sess-1", 1, seq, event);
        }
        {
            let mut workers = broker.workers.lock();
            let snapshot = &mut workers.get_mut("sess-1").unwrap().snapshot;
            snapshot.state = WorkerState::Running;
            snapshot.background_tasks = Some(0);
        }

        broker.roll_provider("claude-code", None, false);
        let peer = broker.workers.lock().remove("sess-1").expect("worker");
        broker
            .worker_disconnected("sess-1".to_owned(), peer, None)
            .await;
        broker
            .sessions
            .lock()
            .get("sess-1")
            .and_then(|session| session.agent_session_id.clone())
    }

    #[tokio::test]
    async fn rollout_replacements_queue_unless_someone_is_waiting() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let slots = broker.cutover_launches.available_permits();
        assert!((2..=8).contains(&slots));
        let held: Vec<_> = (0..slots)
            .map(|_| {
                Arc::clone(&broker.cutover_launches)
                    .try_acquire_owned()
                    .unwrap()
            })
            .collect();
        // A queued idle session waits for a slot.
        let queued = tokio::spawn({
            let broker = Arc::clone(&broker);
            async move { broker.cutover_permit("sess-idle").await.is_some() }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!queued.is_finished());
        // A session with a waiting prompt starts at once, without a slot.
        broker
            .pending_commands
            .lock()
            .entry("sess-prompted".to_owned())
            .or_default()
            .push_back(WorkerCommand::Drain);
        let prompted = tokio::time::timeout(
            Duration::from_secs(1),
            broker.cutover_permit("sess-prompted"),
        )
        .await
        .expect("a waited-on session is not queued");
        assert!(prompted.is_none());
        drop(held);
        assert!(queued.await.unwrap());
    }

    #[tokio::test]
    async fn provider_roll_opens_a_fresh_thread_for_a_session_without_a_prompt() {
        // Claude and Codex persist a native thread only at its first prompt;
        // a strict resume of a cleared, still-empty session would crash it.
        let resume = provider_roll_resume_after(&[RuntimeEvent::AgentSessionId {
            agent_session_id: "thread-empty".to_owned(),
            materialized: false,
        }])
        .await;
        assert_eq!(resume, None);
    }

    #[tokio::test]
    async fn provider_roll_resumes_a_thread_that_received_a_prompt() {
        let resume = provider_roll_resume_after(&[
            RuntimeEvent::AgentSessionId {
                agent_session_id: "thread-used".to_owned(),
                materialized: false,
            },
            RuntimeEvent::TurnStarted {
                turn_id: "turn-1".to_owned(),
                command_id: "command-1".to_owned(),
            },
            RuntimeEvent::TurnEnded {
                usage: None,
                turn_id: "turn-1".to_owned(),
                stop_reason: "end_turn".to_owned(),
            },
        ])
        .await;
        assert_eq!(resume.as_deref(), Some("thread-used"));
    }

    #[tokio::test]
    async fn a_worker_gets_its_full_time_again_after_the_whole_machine_paused() {
        let (broker, _session, _commands) = reconnecting_worker_fixture();
        let isolated = || {
            let deferred = heartbeat_sweep::DEFERRED_ISOLATION_LIMIT;
            let sweep = broker.take_stale_workers(WORKER_HEARTBEAT_TIMEOUT, deferred);
            sweep.isolated.len()
        };
        let silent_for = |seconds| {
            broker.workers.lock().values_mut().for_each(|worker| {
                worker.last_seen = Instant::now()
                    .checked_sub(Duration::from_secs(seconds))
                    .expect("monotonic clock origin");
            });
        };
        // Machine and worker stood still for 50 s. The sweep is due at once and
        // can run before the worker is back.
        broker.pauses.beat_at(Duration::from_secs(50));
        silent_for(50);
        assert_eq!(isolated(), 0, "a paused worker was judged lost");
        assert_eq!(broker.workers.lock().len(), 1);

        // It stays silent while the Machine runs on: it is lost.
        broker.pauses.resumed_at(Duration::from_secs(44));
        silent_for(94);
        assert_eq!(isolated(), 0);
        broker.pauses.resumed_at(Duration::from_secs(45));
        silent_for(95);
        assert_eq!(isolated(), 1);
        assert!(broker.workers.lock().is_empty());
    }

    #[tokio::test]
    async fn heartbeat_sweep_separates_broker_read_backlog_from_silent_workers() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let mut sockets = Vec::new();
        for (connection_id, session_id) in [(1, "sess-silent"), (2, "sess-lagging")] {
            let (tx, _rx) = mpsc::unbounded_channel();
            broker
                .register_worker(WorkerRegistration {
                    session_id: session_id.to_owned(),
                    epoch: format!("epoch-{connection_id}"),
                    generation: "gen-1".to_owned(),
                    executable: None,
                    fallback_for: None,
                    connection_id,
                    tx,
                })
                .expect("register worker");
            broker.sessions.lock().insert(
                session_id.to_owned(),
                StartSession {
                    account_scope: None,
                    agent_no: None,
                    session_id: session_id.to_owned(),
                    provider: "codex".to_owned(),
                    provider_version: String::new(),
                    provider_generation_digest: String::new(),
                    provider_account_id: crate::provider_account::ProviderAccountId::default(),
                    provider_auth_generation: None,
                    provider_credential_auth_generation: None,
                    provider_behavior: None,
                    cwd: "/tmp".to_owned(),
                    agent_session_id: None,
                    system: false,
                    context_window: None,
                    auto_compact_token_limit: None,
                    cache_protection: None,
                    generation: "gen-1".to_owned(),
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
            );
            let (broker_end, worker_end) = UnixStream::pair().expect("worker socket pair");
            broker.attach_worker_receive_probe(session_id, connection_id, broker_end.as_fd(), None);
            broker
                .workers
                .lock()
                .get_mut(session_id)
                .expect("registered worker")
                .last_seen = Instant::now()
                .checked_sub(Duration::from_secs(60))
                .expect("monotonic clock origin");
            sockets.push((broker_end, worker_end));
        }
        // The lagging worker already delivered a frame the broker never read.
        write_frame(&mut sockets[1].1, &Frame::Heartbeat)
            .await
            .expect("queue worker heartbeat");

        let sweep = broker.take_stale_workers(Duration::from_secs(45), Duration::from_secs(300));
        assert_eq!(sweep.lagging.len(), 1);
        assert_eq!(sweep.lagging[0].0, "sess-lagging");
        assert!(sweep.lagging[0].1 > 0);
        assert!(broker.workers.lock().contains_key("sess-lagging"));
        let [(session_id, peer, detail)] = <[_; 1]>::try_from(sweep.isolated).ok().unwrap();
        assert_eq!(session_id, "sess-silent");
        assert!(detail.starts_with("worker heartbeat timed out after 60s"));

        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        broker
            .worker_disconnected(session_id, peer, Some(detail.clone()))
            .await;
        let Some(Frame::Snapshot { worker }) = controller_rx.recv().await else {
            panic!("crashed worker snapshot");
        };
        assert_eq!(worker.state, WorkerState::Crashed);
        assert_eq!(worker.exit_detail, Some(detail));

        // A worker held in memory reclaim is alive: it keeps its turn until
        // the same bound.
        let hub = liveness::Hub::default();
        let observed = hub.connect("sess-lagging", 2, "epoch-2", None, None);
        observed.stall_on_memory();
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut("sess-lagging").expect("kept worker");
            worker.receive_probe = None;
            worker.liveness = Some(observed);
        }
        let sweep = broker.take_stale_workers(Duration::from_secs(45), Duration::from_secs(300));
        assert!(sweep.isolated.is_empty() && sweep.lagging.is_empty());
        assert_eq!(sweep.throttled.len(), 1);
        assert_eq!(sweep.throttled[0].0, "sess-lagging");
        broker
            .workers
            .lock()
            .get_mut("sess-lagging")
            .expect("kept worker")
            .receive_probe = Some(Arc::new(
            sockets[1].0.as_fd().try_clone_to_owned().expect("probe"),
        ));

        // A backlog that never drains is still bounded.
        let sweep = broker.take_stale_workers(Duration::from_secs(45), Duration::from_secs(30));
        assert!(sweep.lagging.is_empty());
        let [(session_id, _, detail)] = <[_; 1]>::try_from(sweep.isolated).ok().unwrap();
        assert_eq!(session_id, "sess-lagging");
        assert!(detail.contains("bytes of worker output queued"));
        assert!(broker.workers.lock().is_empty());
    }

    fn reconnecting_worker_fixture() -> (Broker, StartSession, mpsc::UnboundedReceiver<Frame>) {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let (tx, rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-1".to_owned(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .expect("register worker");
        let launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-1".to_owned(),
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: Some("agent-1".to_owned()),
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".to_owned(),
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
        };
        broker.update_snapshot(
            WorkerSnapshot {
                agent_no: None,
                session_id: "sess-1".to_owned(),
                worker_epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                launch: Some(launch.clone()),
                state: WorkerState::Busy,
                agent_session_id: Some("agent-1".to_owned()),
                native_thread_materialized: None,
                current_turn_id: Some("turn-1".to_owned()),
                supports_current_turn: false,
                delivery_controls: crate::runtime_wire::DeliveryControls::default(),
                btw: None,
                wrap_up_steering: false,
                supports_subagent_cancel: false,
                last_runtime_seq: 10,
                pending_permissions: Vec::new(),
                config_options: None,
                context_used: None,
                context_size: None,
                pending_prompt_count: 0,
                drain_requested: false,
                exit_detail: None,
                background_tasks: Some(0),
                reports_worker_pins: false,
                worker_pinned_background_tasks: None,
                native_cycle_id: None,
                native_cycle_active: false,
                incarnation: None,
                account_unit: None,
                uncertain_effect: None,
                crashed_drain_active: false,
            },
            1,
        );
        (broker, launch, rx)
    }

    #[test]
    fn machine_floor_cold_start_waits_for_launch_and_flushes_once() {
        let prompt = |id: &str| WorkerCommand::Prompt {
            command_id: id.into(),
            turn_id: id.into(),
            content: vec![],
            cmid: None,
            trace: None,
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        };
        for protected in [false, true] {
            let (mut broker, mut launch, _) = reconnecting_worker_fixture();
            let dir = tempfile::tempdir().unwrap();
            broker.args.provider_store = Arc::new(
                crate::machine_plugins::MachinePluginStore::new(
                    dir.path(),
                    crate::machine_protocol::Platform::Linux,
                    "x86_64".into(),
                )
                .unwrap(),
            );
            if protected {
                broker
                    .args
                    .provider_store
                    .install_floor_worker_fixture(&mut launch);
            }
            let id = "sess-1";
            let mut snapshot = broker.workers.lock().remove(id).unwrap().snapshot;
            snapshot.launch = Some(launch);
            snapshot.state = WorkerState::Running;
            snapshot.current_turn_id = None;
            broker.sessions.lock().clear();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (ctrl, mut acks) = mpsc::unbounded_channel();
            broker.install_controller(ctrl);
            crate::machine_floor::TEST_ADMITTED_VENDOR.sync_scope("antigravity",||{
                broker.route_prompt_guarded(id,prompt("queued"));
                let mut peer=account_unit::new_registered_peer(id,"epoch-1","gen-1",None,2,tx,false,false);
                peer.floor_confined=protected;
                broker.workers.lock().insert(id.into(),peer);
                broker.route_prompt_guarded(id,prompt("registering"));
                broker.mark_worker_welcomed(id,2);
                broker.flush_pending(id);
                broker.route_prompt_guarded(id,prompt("welcomed"));
                assert!(!broker.update_snapshot(snapshot.clone(),1));
                assert!(rx.try_recv().is_err() && acks.try_recv().is_err());
                assert_eq!(broker.pending_commands.lock()[id].len(),3);
                assert!(broker.update_snapshot(snapshot.clone(),2));
                assert_eq!(broker.workers.lock()[id].floor_binding.is_some(),protected);
                assert!(broker.update_snapshot(snapshot,2));
                for expected in ["queued","registering","welcomed"] {
                    assert!(matches!(rx.try_recv(),Ok(Frame::WorkerCommand{command:WorkerCommand::Prompt{command_id,..},..}) if command_id==expected));
                }
                assert!(broker.pending_commands.lock().is_empty());
                assert!(rx.try_recv().is_err() && acks.try_recv().is_err());
            });
        }
    }

    /// A surviving worker reports its launch once, before the restarted
    /// Machine has its first egress witness. That report must still be adopted,
    /// or every later Ensure refuses the worker's unchanged subscription.
    #[tokio::test]
    async fn surviving_protected_worker_is_adopted_before_the_first_witness() {
        let prompt = |id: &str| WorkerCommand::Prompt {
            command_id: id.into(),
            turn_id: id.into(),
            content: vec![],
            cmid: None,
            trace: None,
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        };
        let (mut broker, mut launch, _) = reconnecting_worker_fixture();
        let dir = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                dir.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let store = Arc::clone(&broker.args.provider_store);
        store.install_floor_worker_fixture(&mut launch);
        launch.provider_account_id = uuid::Uuid::new_v4().to_string().parse().unwrap();
        launch.provider_auth_generation = Some(7);
        store.begin_bound_account_worker(&launch).unwrap();
        let id = "sess-1";
        let mut snapshot = broker.workers.lock().remove(id).unwrap().snapshot;
        snapshot.launch = Some(launch.clone());
        snapshot.state = WorkerState::Running;
        snapshot.current_turn_id = None;
        broker.sessions.lock().clear();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (ctrl, mut acks) = mpsc::unbounded_channel();
        broker.install_controller(ctrl);
        let mut peer =
            account_unit::new_registered_peer(id, "epoch-1", "gen-1", None, 2, tx, false, false);
        peer.floor_confined = true;
        broker.workers.lock().insert(id.into(), peer);
        broker.mark_worker_welcomed(id, 2);

        crate::machine_floor::MISSING_POLICY.sync_scope((), || {
            assert!(
                broker
                    .verify_agent_declaration(&mut launch.clone())
                    .is_err()
            );
            let mut unsigned = snapshot.clone();
            unsigned
                .launch
                .as_mut()
                .unwrap()
                .provider_generation_digest
                .clear();
            assert!(!broker.update_snapshot(unsigned, 2));
            assert!(broker.update_snapshot(snapshot.clone(), 2));
            // Adoption is not admission: without a live floor nothing is sent.
            broker.route_prompt_guarded(id, prompt("early"));
            assert!(rx.try_recv().is_err());
            assert!(matches!(
                acks.try_recv(),
                Ok(Frame::CommandAck { accepted: false, reason: Some(reason), .. })
                    if reason == "unhanded: machine floor refused"
            ));
        });

        crate::machine_floor::TEST_ADMITTED_VENDOR
            .scope("antigravity", async {
                assert!(
                    broker
                        .account_binding_matches(&launch, false)
                        .await
                        .unwrap()
                );
                broker.route_prompt_guarded(id, prompt("after"));
                assert!(matches!(
                    rx.try_recv(),
                    Ok(Frame::WorkerCommand { command: WorkerCommand::Prompt { command_id, .. }, .. })
                        if command_id == "after"
                ));
            })
            .await;
    }

    #[tokio::test]
    async fn active_mode_first_launch_of_protected_worker_registers_lease_and_allows_prompt() {
        let prompt = |id: &str| WorkerCommand::Prompt {
            command_id: id.into(),
            turn_id: id.into(),
            content: vec![],
            cmid: None,
            trace: None,
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        };
        let (mut broker, mut launch, _) = reconnecting_worker_fixture();
        let dir = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                dir.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        broker
            .args
            .provider_store
            .install_floor_worker_fixture(&mut launch);
        let id = "sess-r2-active-first-launch";
        launch.session_id = id.into();
        let mut snapshot = broker.workers.lock().remove("sess-1").unwrap().snapshot;
        snapshot.session_id = id.into();
        snapshot.launch = Some(launch);
        snapshot.state = WorkerState::Running;
        snapshot.current_turn_id = None;
        broker.sessions.lock().clear();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (ctrl, _acks) = mpsc::unbounded_channel();
        broker.install_controller(ctrl);
        crate::machine_floor::p10_runtime::remove_worker_lease(id);

        crate::machine_floor::p10_runtime::TEST_P10_MACHINE_MODE
            .scope(crate::matrix_policy_floor::EnforcementMode::Active, async {
                crate::machine_floor::TEST_ADMITTED_VENDOR
                    .scope("antigravity", async {
                        let mut peer = account_unit::new_registered_peer(
                            id, "epoch-1", "gen-1", None, 2, tx, false, false,
                        );
                        peer.floor_confined = true;
                        broker.workers.lock().insert(id.into(), peer);
                        broker.mark_worker_welcomed(id, 2);
                        // Queue a prompt while snapshot.launch is still None.
                        broker.route_prompt_guarded(id, prompt("p1"));
                        assert!(rx.try_recv().is_err());

                        // First launch snapshot arrives -> registers lease and flushes prompt!
                        assert!(broker.update_snapshot(snapshot.clone(), 2));
                        assert!(
                            matches!(
                                rx.try_recv(),
                                Ok(Frame::WorkerCommand {
                                    command: WorkerCommand::Prompt { command_id, .. },
                                    ..
                                }) if command_id == "p1"
                            ),
                            "first launch of protected worker must register lease and deliver prompt in Active mode"
                        );
                        assert!(
                            crate::machine_floor::p10_runtime::worker_lease_allows_prompt(
                                id,
                                "antigravity"
                            )
                        );
                    })
                    .await;
            })
            .await;

        crate::machine_floor::p10_runtime::remove_worker_lease(id);
    }

    #[tokio::test]
    async fn active_mode_surviving_host_cgroup_confined_worker_gets_lease_on_first_launch() {
        let (mut broker, mut launch, _) = reconnecting_worker_fixture();
        let dir = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                dir.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        broker
            .args
            .provider_store
            .install_floor_worker_fixture(&mut launch);
        let id = "sess-r3-restart-cgroup";
        launch.session_id = id.into();
        launch.provider_account_id = "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap();
        launch.provider_auth_generation = Some(1);
        launch.cwd = format!("/worktrees/{id}");
        let pending: crate::execution_environment::ColocatedPendingV1 =
            serde_json::from_value(serde_json::json!({
                "schema": 1,
                "phase": "colocated_pending_v1",
                "preparation_id": "prepare-r3",
                "session_id": id,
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
                    worktree_id: id.into(),
                    source_path: "/source/repo".into(),
                    cwd: launch.cwd.clone(),
                },
                "incarnation-r3".into(),
            )
            .unwrap();
        launch.execution_binding =
            Some(crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(binding).unwrap(),
            ));
        assert!(worker_launch::colocated_launch(&launch).is_some());
        let mut snapshot = broker.workers.lock().remove("sess-1").unwrap().snapshot;
        snapshot.session_id = id.into();
        snapshot.launch = Some(launch);
        snapshot.state = WorkerState::Running;
        snapshot.current_turn_id = None;
        // Simulate Machine restart: broker.sessions is empty and peer connects with launch=None.
        broker.sessions.lock().clear();
        let (tx, _rx) = mpsc::unbounded_channel();
        let (ctrl, _acks) = mpsc::unbounded_channel();
        broker.install_controller(ctrl);
        crate::machine_floor::p10_runtime::remove_worker_lease(id);

        let isolated = Arc::new(Mutex::new(Vec::<String>::new()));
        let isolated_sink = Arc::clone(&isolated);
        crate::machine_floor::p10_runtime::resident_leases().set_isolation_hook(Some(Arc::new(
            move |key, _unit, _reason| {
                isolated_sink.lock().push(key.to_owned());
            },
        )));

        crate::machine_floor::p10_runtime::TEST_P10_MACHINE_MODE
            .scope(crate::matrix_policy_floor::EnforcementMode::Active, async {
                crate::machine_floor::TEST_ADMITTED_VENDOR
                    .scope("antigravity", async {
                        let mut peer = account_unit::new_registered_peer(
                            id, "epoch-1", "gen-1", None, 2, tx, false, false,
                        );
                        // Simulate observe_worker_floor result: unit_verified=false,
                        // host_cgroup_verified=true persisted on WorkerPeer while launch=None.
                        peer.floor_confined = false;
                        peer.host_cgroup_confined = true;
                        broker.workers.lock().insert(id.into(), peer);
                        broker.mark_worker_welcomed(id, 2);

                        // First launch snapshot arrives after restart.
                        assert!(broker.update_snapshot(snapshot.clone(), 2));
                        assert!(
                            crate::machine_floor::p10_runtime::worker_lease_allows_prompt(
                                id,
                                "antigravity"
                            ),
                            "surviving host-cgroup-confined protected worker must receive a lease on first launch"
                        );
                    })
                    .await;
            })
            .await;

        crate::machine_floor::p10_runtime::resident_leases().set_isolation_hook(None);
        assert!(
            !isolated.lock().iter().any(|k| k.contains(id)),
            "host-cgroup-confined surviving worker must NOT be isolated: {:?}",
            isolated.lock()
        );
        crate::machine_floor::p10_runtime::remove_worker_lease(id);
    }

    #[tokio::test]
    async fn machine_floor_adoption_steer_cancellation_and_lost_ack() {
        let (broker, mut launch, mut rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (tx, mut acks) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        launch.provider = "matrix-pi-anthropic".into();
        launch.provider_generation_digest = format!("sha256:{}", "a".repeat(64));
        let snapshot = {
            let mut workers = broker.workers.lock();
            let peer = workers.get_mut("sess-1").unwrap();
            peer.floor_confined = true;
            peer.snapshot.launch = Some(launch.clone());
            peer.snapshot.supports_current_turn = true;
            peer.snapshot.delivery_controls.version =
                crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION;
            peer.snapshot.delivery_controls.next_checkpoint = true;
            peer.snapshot.clone()
        };
        crate::machine_floor::MISSING_POLICY.scope((),async {
            assert!(broker.verify_floor_snapshot(&snapshot,1).is_none());
            let source:cowboy_provider_sdk::StandardProviderSource=serde_json::from_str(include_str!("../../../plugins/matrix-pi-anthropic/provider.json")).unwrap();
            let mut manifest=cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap().manifest;
            launch.provider_version=manifest.version.clone();
            launch.provider_behavior=Some(manifest.runtime.behavior.clone());
            crate::machine_floor::worker_contract(&manifest,&launch).unwrap();
            manifest.authentication.portable_schema="anthropic-oauth-v9".into();
            assert!(crate::machine_floor::worker_contract(&manifest,&launch).is_err());
            let target=crate::runtime_wire::DeliveryTarget{worker_epoch:"epoch-1".into(),turn_id:"turn-1".into()};
            assert_current_turn_routes(&broker,&mut rx,&mut acks,&target,[false,true]).await;
            broker.dispatched_prompts.lock().record("sess-1","lost","epoch-1");
            broker.route_prompt_guarded("sess-1",WorkerCommand::Prompt{
                command_id:"lost".into(),turn_id:"turn-1".into(),content:vec![],cmid:None,trace:None,echo_artifacts:false,observe_subagents:false,expected_worker_epoch:None,acknowledged_uncertain_sequence:None,
            });
            assert!(matches!(acks.try_recv(),Ok(Frame::CommandAck{accepted:false, reason:Some(reason),..}) if reason.starts_with("delivery_ambiguous:")));
            assert_eq!(broker.dispatched_prompts.lock().get("sess-1","lost"),Some("epoch-1"));
            assert!(rx.try_recv().is_err());
        }).await;
    }

    async fn assert_current_turn_routes(
        broker: &Arc<Broker>,
        worker_rx: &mut mpsc::UnboundedReceiver<Frame>,
        ctrl_rx: &mut mpsc::UnboundedReceiver<Frame>,
        target: &crate::runtime_wire::DeliveryTarget,
        expected: [bool; 2],
    ) {
        let content = vec![serde_json::json!({"type":"text","text":"correction"})];
        for (command, forwarded, allowed, refusal) in [
            (
                CoreCommand::Steer {
                    session_id: "sess-1".into(),
                    command_id: "steer".into(),
                    worker_epoch: target.worker_epoch.clone(),
                    turn_id: target.turn_id.clone(),
                    content: content.clone(),
                    cmid: "join".into(),
                    next_checkpoint: true,
                },
                WorkerCommand::Steer {
                    command_id: "steer".into(),
                    worker_epoch: target.worker_epoch.clone(),
                    turn_id: target.turn_id.clone(),
                    content: content.clone(),
                    cmid: "join".into(),
                    next_checkpoint: true,
                },
                expected[0],
                "current turn is unavailable",
            ),
            (
                CoreCommand::CancelTurn {
                    session_id: "sess-1".into(),
                    command_id: "cancel".into(),
                    target: target.clone(),
                    cmid: "stop".into(),
                },
                WorkerCommand::CancelTurn {
                    command_id: "cancel".into(),
                    target: target.clone(),
                    cmid: "stop".into(),
                },
                expected[1],
                "cancellation target expired",
            ),
        ] {
            handle_core_command(broker, command).await;
            if allowed {
                assert_eq!(
                    worker_rx.try_recv().unwrap(),
                    Frame::WorkerCommand {
                        session_id: "sess-1".into(),
                        command: forwarded,
                    }
                );
            } else {
                assert!(worker_rx.try_recv().is_err());
                assert_eq!(
                    ctrl_rx.try_recv().unwrap(),
                    Frame::CommandAck {
                        busy: None,
                        session_id: "sess-1".into(),
                        command_id: worker_command_id(&forwarded).unwrap().into(),
                        accepted: false,
                        reason: Some(refusal.into()),
                    }
                );
            }
            assert!(ctrl_rx.try_recv().is_err());
            assert!(worker_rx.try_recv().is_err());
        }
        assert!(
            broker.pending_commands.lock().is_empty(),
            "never queue a current-turn command"
        );
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_broker_routes_only_live_targets() {
        use crate::runtime_wire::DeliveryTarget;

        let (broker, _, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        broker.install_controller(ctrl_tx);
        let mut active = broker.workers.lock()["sess-1"].snapshot.clone();
        active.drain_requested = true;
        active.background_tasks = Some(1);
        active.supports_current_turn = true;
        active.delivery_controls.version =
            crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION;
        active.delivery_controls.next_checkpoint = true;
        let target = DeliveryTarget {
            worker_epoch: active.worker_epoch.clone(),
            turn_id: "turn-1".into(),
        };
        for (state, turn, native, crashed_fenced, replacing, expected) in [
            (
                WorkerState::Busy,
                Some("turn-1"),
                None,
                false,
                false,
                [true, true],
            ),
            (
                WorkerState::Draining,
                None,
                Some("native-cycle"),
                false,
                false,
                [true, false],
            ),
            (
                WorkerState::Draining,
                None,
                None,
                false,
                false,
                [false, false],
            ),
            (
                WorkerState::Busy,
                Some("turn-1"),
                None,
                true,
                false,
                [false, false],
            ),
            (
                WorkerState::Busy,
                Some("turn-1"),
                None,
                false,
                true,
                [false, false],
            ),
            (
                WorkerState::Crashed,
                Some("turn-1"),
                None,
                false,
                false,
                [false, false],
            ),
            (
                WorkerState::Exited,
                Some("turn-1"),
                None,
                false,
                false,
                [false, false],
            ),
        ] {
            {
                let mut workers = broker.workers.lock();
                let worker = workers.get_mut("sess-1").unwrap();
                worker.snapshot = active.clone();
                worker.snapshot.state = state;
                worker.snapshot.current_turn_id = turn.map(str::to_owned);
                worker.snapshot.native_cycle_id = native.map(str::to_owned);
                worker.crashed_drain_fenced = crashed_fenced;
                let mut replacing_map = broker.replacing.lock();
                replacing_map.remove("sess-1");
                if replacing {
                    replacing_map.insert("sess-1".into(), "gen-1".into());
                }
            }
            let addressed = DeliveryTarget {
                turn_id: native.unwrap_or("turn-1").into(),
                ..target.clone()
            };
            assert_current_turn_routes(&broker, &mut worker_rx, &mut ctrl_rx, &addressed, expected)
                .await;
        }
        broker.workers.lock().get_mut("sess-1").unwrap().snapshot = active.clone();
        for stale in [
            DeliveryTarget {
                worker_epoch: "old-epoch".into(),
                ..target.clone()
            },
            DeliveryTarget {
                turn_id: "old-turn".into(),
                ..target.clone()
            },
        ] {
            assert_current_turn_routes(
                &broker,
                &mut worker_rx,
                &mut ctrl_rx,
                &stale,
                [false, false],
            )
            .await;
        }
        active.delivery_controls.next_checkpoint = false;
        broker.workers.lock().get_mut("sess-1").unwrap().snapshot = active;
        assert_current_turn_routes(
            &broker,
            &mut worker_rx,
            &mut ctrl_rx,
            &target,
            [false, true],
        )
        .await;
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_broker_gates_retained_workers_before_snapshot() {
        use crate::runtime_wire::DeliveryTarget;

        for version in [0, 1, 2] {
            let (broker, _, mut worker_rx) = reconnecting_worker_fixture();
            let broker = Arc::new(broker);
            let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
            broker.install_controller(ctrl_tx);
            let mut active = broker.workers.lock()["sess-1"].snapshot.clone();
            active.supports_current_turn = true;
            active.delivery_controls.version = version;
            active.delivery_controls.next_checkpoint = true;
            active.background_tasks = Some(1);
            broker.workers.lock().get_mut("sess-1").unwrap().snapshot = active.clone();
            let target = DeliveryTarget {
                worker_epoch: active.worker_epoch.clone(),
                turn_id: "turn-1".into(),
            };
            if version > 0 {
                assert_current_turn_routes(
                    &broker,
                    &mut worker_rx,
                    &mut ctrl_rx,
                    &target,
                    [true, true],
                )
                .await;
            }

            handle_core_command(
                &broker,
                CoreCommand::DrainSession {
                    session_id: "sess-1".into(),
                    generation: "gen-2".into(),
                },
            )
            .await;
            assert!(matches!(
                ctrl_rx.try_recv().unwrap(),
                Frame::Snapshot { worker } if worker.drain_requested
                    && worker.delivery_controls.version == version
            ));
            assert!(matches!(
                worker_rx.try_recv().unwrap(),
                Frame::WorkerCommand {
                    command: WorkerCommand::Drain,
                    ..
                }
            ));
            // The worker has not yet answered Drain. Broker-owned intent
            // already fences old workers, even if their capabilities are true.
            let allowed = version >= 2;
            assert_current_turn_routes(
                &broker,
                &mut worker_rx,
                &mut ctrl_rx,
                &target,
                [allowed, allowed],
            )
            .await;
        }
    }

    #[test]
    fn a_crashed_placeholder_snapshot_carries_the_recorded_launch_failure() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-launch".to_owned(),
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".to_owned(),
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
        };
        broker
            .sessions
            .lock()
            .insert("sess-launch".to_owned(), launch);
        broker.startup_failures.lock().insert(
            "sess-launch".to_owned(),
            "Plugin requires install attempt reconciliation".to_owned(),
        );

        broker
            .session_states
            .lock()
            .insert("sess-launch".to_owned(), WorkerState::Starting);
        let starting = broker.snapshots().into_iter().next().expect("placeholder");
        assert_eq!(starting.state, WorkerState::Starting);
        assert!(
            starting.exit_detail.is_none(),
            "a launch still in progress reports no exit detail"
        );

        broker
            .session_states
            .lock()
            .insert("sess-launch".to_owned(), WorkerState::Crashed);
        let crashed = broker.snapshots().into_iter().next().expect("placeholder");
        assert_eq!(crashed.state, WorkerState::Crashed);
        assert_eq!(
            crashed.exit_detail.as_deref(),
            Some("Plugin requires install attempt reconciliation")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn account_quiesce_fences_a_session_that_never_launched_here() {
        let (mut broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                temp.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        broker.args.provider_store = store.clone();
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let broker = Arc::new(broker);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        while rx.try_recv().is_ok() {}
        broker
            .quiesce_account_session("never".into(), "stop".into(), account.clone())
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck { accepted: true, .. })
        ));
        assert!(store.account_stop_matches("never", &account).unwrap());
        assert!(
            store
                .account_worker_exit_current("never")
                .unwrap()
                .is_some_and(|receipt| receipt.unlaunched && receipt.tree_exited)
        );
        // A launch still in flight is not proof of absence.
        broker.launching.lock().insert("starting".into());
        broker
            .quiesce_account_session("starting".into(), "stop".into(), account.clone())
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(
            store
                .account_worker_exit_current("starting")
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn account_quiesce_is_scoped_confirmed_and_preserves_the_session() {
        let (mut broker, mut launch, _worker_rx) = reconnecting_worker_fixture();
        let temp = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                temp.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        launch.provider_account_id = account.clone();
        launch.provider_version = "fixture-version".into();
        launch.provider_generation_digest = "fixture-digest".into();
        launch.provider_auth_generation = Some(1);
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let broker = Arc::new(broker);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        while rx.try_recv().is_ok() {}
        broker
            .quiesce_account_session("sess-1".into(), "wrong".into(), Default::default())
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(!broker.account_quiesced_sessions.lock().contains("sess-1"));
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-1".into(), u32::MAX);
        broker
            .quiesce_account_session("sess-1".into(), "uncertain".into(), account.clone())
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(broker.workers.lock().contains_key("sess-1"));
        assert!(rx.try_recv().is_err());
        // Even after the worker becomes idle, ordinary hibernation cannot
        // forget its declaration or clear an account revocation fence.
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .snapshot
            .state = WorkerState::Running;
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .snapshot
            .current_turn_id = None;
        broker
            .hibernate_session("sess-1".into(), "hibernate".into(), None)
            .await;
        assert!(matches!(rx.recv().await,
            Some(Frame::CommandAck { accepted: false, reason: Some(reason), .. })
                if reason.contains("account session is quiesced")));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        broker.direct_worker_pids.lock().remove("sess-1");
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .snapshot
            .state = WorkerState::Busy;
        // Account revocation may stop a busy worker without deleting it.
        broker
            .quiesce_account_session("sess-1".into(), "stop".into(), account.clone())
            .await;
        assert!(
            matches!(rx.recv().await, Some(Frame::Snapshot { worker }) if worker.state == WorkerState::Exited && worker.agent_session_id.as_deref() == Some("agent-1") && worker.background_tasks.is_none())
        );
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck { accepted: true, .. })
        ));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(broker.spawn_and_wait_ready(&launch).await.is_err());
        // Even an unchanged Reset declaration cannot bypass the account fence.
        broker.reset_session(launch.clone(), "reset".into()).await;
        assert!(matches!(rx.recv().await,
            Some(Frame::CommandAck { accepted: false, reason: Some(reason), .. })
                if reason.contains("account session is quiesced")));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        broker
            .quiesce_account_session("sess-1".into(), "retry".into(), account.clone())
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck { accepted: true, .. })
        ));
        assert!(rx.try_recv().is_err());
        let restarted = Arc::new(Broker::new(broker.args.clone()));
        assert!(restarted.account_quiesced_sessions.lock().is_empty());
        assert!(restarted.account_session_stopped("sess-1"));
        assert!(restarted.spawn_and_wait_ready(&launch).await.is_err());
        let (worker_tx, _) = mpsc::unbounded_channel();
        assert!(
            restarted
                .register_worker(WorkerRegistration {
                    session_id: "sess-1".into(),
                    epoch: "old".into(),
                    generation: "gen-1".into(),
                    executable: None,
                    fallback_for: None,
                    connection_id: 2,
                    tx: worker_tx,
                })
                .is_err()
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        restarted.install_controller(tx);
        while rx.try_recv().is_ok() {}
        restarted.ensure_session(launch.clone()).await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        restarted
            .reset_session(launch, "reset-after-restart".into())
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        restarted
            .quiesce_account_session("sess-1".into(), "reconcile".into(), account)
            .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck { accepted: false, reason: Some(reason), .. })
                if reason.contains("ownership reconciliation")
        ));
    }

    #[test]
    fn exited_account_worker_cannot_register_without_a_new_launch() {
        let (mut broker, _, _) = reconnecting_worker_fixture();
        let temp = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                temp.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let launch = broker
            .args
            .provider_store
            .begin_account_worker("sess-1", &account)
            .unwrap();
        broker
            .args
            .provider_store
            .record_account_worker_exit_current("sess-1", &account, launch)
            .unwrap();
        let (tx, _) = mpsc::unbounded_channel();
        let result = broker.register_worker(WorkerRegistration {
            session_id: "sess-1".into(),
            epoch: "late".into(),
            generation: "gen-1".into(),
            executable: None,
            fallback_for: None,
            connection_id: 9,
            tx,
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("no live launch reservation")
        );
        assert_ne!(broker.workers.lock()["sess-1"].epoch, "late");
    }

    #[tokio::test]
    async fn adoption_and_reset_cannot_replace_a_subscription() {
        for retain_declaration in [false, true] {
            let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
            if retain_declaration {
                broker
                    .sessions
                    .lock()
                    .insert("sess-1".into(), launch.clone());
                broker
                    .workers
                    .lock()
                    .get_mut("sess-1")
                    .unwrap()
                    .snapshot
                    .launch = None;
            } else {
                broker.sessions.lock().remove("sess-1");
            }
            let broker = Arc::new(broker);
            let (tx, mut rx) = mpsc::unbounded_channel();
            broker.install_controller(tx);
            while rx.try_recv().is_ok() {}
            while worker_rx.try_recv().is_ok() {}
            let mut replacement = launch.clone();
            replacement.provider_account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
            broker.ensure_session(replacement.clone()).await;
            assert!(matches!(rx.recv().await,
                Some(Frame::CommandAck { accepted: false, reason: Some(reason), .. })
                    if reason.contains("subscription cannot change")));
            broker.reset_session(replacement, "reset".into()).await;
            assert!(matches!(rx.recv().await,
                Some(Frame::CommandAck { accepted: false, reason: Some(reason), .. })
                    if reason.contains("subscription cannot change")));
            assert!(
                broker
                    .account_binding_matches(&launch, false)
                    .await
                    .unwrap()
            );
            assert!(broker.workers.lock().contains_key("sess-1"));
            assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
            assert!(worker_rx.try_recv().is_err());
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn account_stop_recovery_retries_only_unconfirmed_stops_and_preserves_intent() {
        let (mut broker, _, _) = reconnecting_worker_fixture();
        let temp = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                temp.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        broker.args.spawn_mode = SpawnMode::SystemdUser;
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        for session in ["stopped-a", "stopped-b"] {
            broker
                .args
                .provider_store
                .stop_account_session(session, &account)
                .unwrap();
        }
        let broker = Arc::new(broker);
        let stops = broker.args.provider_store.account_stops().unwrap();
        let mut attempts = Vec::new();
        recover_account_stops_with(Arc::clone(&broker), stops.clone(), |session| {
            assert!(broker.cancelled_sessions.lock().contains(&session));
            assert!(broker.account_session_stopped(&session));
            attempts.push(session.clone());
            std::future::ready(session != "stopped-a" || attempts.len() > 1)
        })
        .await;
        assert_eq!(attempts, ["stopped-a", "stopped-b", "stopped-a"]);
        assert_eq!(broker.args.provider_store.account_stops().unwrap(), stops);
        // A substituted account is not authority to stop any process.
        recover_account_stops_with(
            Arc::clone(&broker),
            vec![(
                crate::provider_account::SessionAgentKey::new("stopped-a", 1),
                Default::default(),
            )],
            |_| async {
                panic!("invalid recovery evidence must have no process effect");
            },
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn failed_start_cleanup_fences_fallback_until_explicit_reconciliation() {
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-1".into(), u32::MAX);
        assert!(!broker.force_recycle_failed_start("sess-1").await);
        assert!(broker.workers.lock().contains_key("sess-1"));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        // The fallback path must fail before launching another native process,
        // even when its caller discarded the cleanup result.
        assert!(broker.spawn_and_wait_ready(&launch).await.is_err());
        assert_eq!(
            broker.direct_worker_pids.lock().get("sess-1"),
            Some(&u32::MAX)
        );
        broker.direct_worker_pids.lock().remove("sess-1");
        broker.direct_worker_trees.lock().insert("sess-1".into());
        assert!(!broker.force_recycle_failed_start("sess-1").await);
        assert!(broker.workers.lock().contains_key("sess-1"));
        assert!(broker.spawn_and_wait_ready(&launch).await.is_err());
        broker.direct_worker_trees.lock().remove("sess-1");
        assert!(broker.force_recycle_failed_start("sess-1").await);
        assert!(!broker.workers.lock().contains_key("sess-1"));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(broker.spawn_and_wait_ready(&launch).await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires user systemd"]
    async fn collected_default_systemd_worker_can_be_recycled() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let (mut broker, mut launch, _worker_rx) = reconnecting_worker_fixture();
        broker.args.socket = temp.path().join("broker.sock");
        broker.args.spawn_mode = SpawnMode::SystemdUser;
        broker.args.desired_generation = "gen-1".into();
        broker.args.worker_ready_timeout = Duration::from_secs(2);
        let unit = worker_unit_name(&broker.args.socket, "sess-1");
        let status = Command::new("systemd-run")
            .args([
                "--user",
                "--quiet",
                "--wait",
                "--collect",
                "--unit",
                &unit,
                "sh",
                "-c",
                "exit 0",
            ])
            .status()
            .await
            .unwrap();
        assert!(status.success());
        let observed = Command::new("systemctl")
            .args(["--user", "show", &unit, "--property=LoadState", "--value"])
            .output()
            .await
            .unwrap();
        assert!(observed.status.success());
        assert_eq!(
            String::from_utf8(observed.stdout).unwrap().trim(),
            "not-found"
        );
        assert!(broker.force_recycle_failed_start("sess-1").await);
        assert!(!broker.workers.lock().contains_key("sess-1"));
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));

        // Exercise Reset and the subsequent Ensure through real transient
        // launches. The fixture exits before readiness without any Provider.
        let marker = temp.path().join("launches");
        let worker = temp.path().join("worker");
        std::fs::write(
            &worker,
            "#!/bin/sh\nprintf 'launched\\n' >> \"$COWBOY_TEST_RESET_MARKER\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
        broker
            .generation_commands
            .lock()
            .insert("gen-1".into(), worker.clone());
        broker.args.worker_command = worker;
        broker.args.worker_environment.insert(
            "COWBOY_TEST_RESET_MARKER".into(),
            marker.to_string_lossy().into_owned(),
        );
        launch.cwd = temp.path().to_string_lossy().into_owned();
        let broker = Arc::new(broker);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        broker
            .reset_session(launch.clone(), "reset-collected".into())
            .await;
        for attempt in 1..=2 {
            if attempt == 2 {
                broker.ensure_session(launch.clone()).await;
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                while broker.launching.lock().contains("sess-1") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
            assert!(broker.sessions.lock().contains_key("sess-1"));
            assert_eq!(
                std::fs::read_to_string(&marker).unwrap().lines().count(),
                attempt
            );
        }
        let mut reset_accepted = false;
        while let Ok(frame) = rx.try_recv() {
            if let Frame::CommandAck {
                command_id,
                accepted,
                ..
            } = frame
                && command_id == "reset-collected"
            {
                assert!(accepted);
                reset_accepted = true;
            }
        }
        assert!(reset_accepted);

        // Absence alone still cannot retire an uncertain named launch.
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        broker
            .args
            .provider_store
            .begin_account_worker("named", &account)
            .unwrap();
        assert!(
            systemd_exit::confirm_recycled(
                &broker.args.provider_store,
                "named",
                &format!("{unit}.service")
            )
            .await
            .is_err()
        );
        assert!(
            !broker
                .args
                .provider_store
                .account_worker_exit_current("named")
                .unwrap()
                .unwrap()
                .tree_exited
        );
    }

    #[tokio::test]
    async fn direct_stop_requires_durable_tree_exit_after_pid_map_loss() {
        let (mut broker, _, _) = reconnecting_worker_fixture();
        let temp = tempfile::tempdir().unwrap();
        broker.args.provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                temp.path(),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let launch = broker
            .args
            .provider_store
            .begin_account_worker("sess-1", &account)
            .unwrap();
        assert!(broker.direct_worker_pids.lock().is_empty());
        assert!(broker.direct_worker_trees.lock().is_empty());
        assert!(!broker.force_recycle_failed_start("sess-1").await);
        assert!(broker.workers.lock().contains_key("sess-1"));
        broker
            .args
            .provider_store
            .record_account_worker_exit_current("sess-1", &account, launch)
            .unwrap();
        assert!(broker.force_recycle_failed_start("sess-1").await);
        assert!(!broker.workers.lock().contains_key("sess-1"));
    }

    #[tokio::test(start_paused = true)]
    async fn hibernation_retains_ownership_when_stop_is_unconfirmed() {
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut idle = broker.snapshots().into_iter().next().unwrap();
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;
        broker.update_snapshot(idle, 1);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        while controller_rx.try_recv().is_ok() {}
        // Outside the signed PID range: no real process can be signalled.
        // Retain ownership to model a leader whose exit was never observed.
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-1".into(), u32::MAX);
        broker
            .hibernate_session("sess-1".into(), "unconfirmed".into(), None)
            .await;
        let Some(Frame::CommandAck {
            accepted, reason, ..
        }) = controller_rx.recv().await
        else {
            panic!("an unconfirmed stop must not publish an Exited snapshot")
        };
        assert!(!accepted);
        assert!(reason.unwrap().contains("unconfirmed"));
        assert!(broker.workers.lock().contains_key("sess-1"));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(controller_rx.try_recv().is_err());
        // Once ownership reconciliation observes exit, retry can finish.
        broker.direct_worker_pids.lock().remove("sess-1");
        broker
            .hibernate_session("sess-1".into(), "retry".into(), None)
            .await;
        assert!(
            matches!(controller_rx.recv().await, Some(Frame::Snapshot { worker }) if worker.state == WorkerState::Exited)
        );
        assert!(matches!(
            controller_rx.recv().await,
            Some(Frame::CommandAck { accepted: true, .. })
        ));
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
    }

    #[tokio::test]
    async fn hibernation_refuses_a_busy_worker_and_releases_an_idle_one() {
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);

        broker
            .hibernate_session("sess-1".to_owned(), "hibernate-1".to_owned(), None)
            .await;
        let Some(Frame::CommandAck {
            accepted, reason, ..
        }) = controller_rx.recv().await
        else {
            panic!("busy hibernation acknowledgement");
        };
        assert!(!accepted);
        assert_eq!(reason.as_deref(), Some("session is busy"));
        assert!(broker.workers.lock().contains_key("sess-1"));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));

        let mut idle = broker.snapshots().into_iter().next().expect("worker");
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;
        broker.update_snapshot(idle, 1);
        while controller_rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}

        broker
            .hibernate_session("sess-1".to_owned(), "hibernate-2".to_owned(), None)
            .await;
        let Some(Frame::Snapshot { worker }) = controller_rx.recv().await else {
            panic!("hibernated worker snapshot");
        };
        assert_eq!(worker.state, WorkerState::Exited);
        assert_eq!(worker.exit_detail.as_deref(), Some("hibernated"));
        // The resumable native id survives for the next ensure.
        assert_eq!(worker.agent_session_id.as_deref(), Some("agent-1"));
        let Some(Frame::CommandAck { accepted, .. }) = controller_rx.recv().await else {
            panic!("hibernation acknowledgement");
        };
        assert!(accepted);
        assert!(matches!(
            worker_rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Stop { .. },
                ..
            })
        ));
        // Nothing relaunches it: the worker and its declaration are released.
        assert!(!broker.workers.lock().contains_key("sess-1"));
        assert!(!broker.sessions.lock().contains_key("sess-1"));
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
    }

    #[tokio::test]
    async fn hibernation_revokes_gateway_cache_protection_only_for_gateway_providers() {
        for gateway in [true, false] {
            let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
            let broker = Arc::new(broker);
            let (controller_tx, _controller_rx) = mpsc::unbounded_channel();
            broker.install_controller(controller_tx);
            let mut idle = broker.snapshots().into_iter().next().expect("worker");
            idle.state = WorkerState::Running;
            idle.current_turn_id = None;
            broker.update_snapshot(idle, 1);
            let mut session = launch.clone();
            if gateway {
                session.provider = "claude-deepseek".to_owned();
                let behavior = crate::provider_behavior::legacy_behavior("claude-deepseek");
                assert!(
                    crate::deepseek_cache::supported_behavior(&behavior.configuration),
                    "fixture must use a cache-protected gateway behavior"
                );
                session.provider_behavior = Some(behavior);
            }
            broker.sessions.lock().insert("sess-1".to_owned(), session);
            broker
                .hibernate_session("sess-1".to_owned(), "hibernate-cache".to_owned(), None)
                .await;
            assert!(!broker.workers.lock().contains_key("sess-1"));
            let revoked = broker.revoked_cache_protection.lock().clone();
            let expected: Vec<(String, &'static str)> = if gateway {
                vec![("sess-1".to_owned(), "session_hibernated")]
            } else {
                Vec::new()
            };
            assert_eq!(revoked, expected);
        }
    }

    fn attach_incarnations(broker: &Broker, root: &Path, writer: bool) {
        *broker.incarnations.lock() = Some(incarnation_process::open(root, writer));
    }

    fn lineage(broker: &Broker) -> Option<(String, u64, incarnations::Origin)> {
        broker
            .incarnations
            .lock()
            .as_ref()
            .and_then(|store| store.get("sess-1"))
            .map(|entry| (entry.incarnation.clone(), entry.epoch, entry.origin))
    }

    #[tokio::test]
    async fn only_an_admitted_writer_stamps_its_lineage_on_every_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let (broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        // No store: nothing is reported.
        assert!(
            broker
                .snapshots()
                .iter()
                .all(|worker| worker.incarnation.is_none())
        );

        let namespace = root.path().join("incarnations");
        attach_incarnations(&broker, &namespace, true);
        let value = broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-1", incarnations::Origin::Adopted)
            .unwrap();
        // Bulk snapshots (Welcome, resync) and individually sent ones agree.
        assert_eq!(
            broker.snapshots()[0].incarnation.as_deref(),
            Some(value.as_str())
        );
        broker.publish_session_state("sess-1", WorkerState::Running);
        let Some(Frame::Snapshot { worker }) = controller_rx.recv().await else {
            panic!("published snapshot");
        };
        assert_eq!(worker.incarnation.as_deref(), Some(value.as_str()));
        // A worker-supplied value is never trusted: the Machine overwrites it.
        let mut forged = broker.snapshots().into_iter().next().unwrap();
        forged.incarnation = Some("f".repeat(32));
        broker.send_controller(Frame::Snapshot {
            worker: Box::new(forged),
        });
        let Some(Frame::Snapshot { worker }) = controller_rx.recv().await else {
            panic!("forged snapshot");
        };
        assert_eq!(worker.incarnation.as_deref(), Some(value.as_str()));
        assert!(
            broker
                .incarnations
                .lock()
                .as_mut()
                .unwrap()
                .end("sess-1")
                .is_ok()
        );
        assert!(broker.snapshots()[0].incarnation.is_none());

        // A reader-only build holds the same record but reports nothing, since
        // it could miss a rotation made by a writer elsewhere.
        broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-1", incarnations::Origin::Adopted)
            .unwrap();
        *broker.incarnations.lock() = None;
        attach_incarnations(&broker, &namespace, false);
        assert!(lineage(&broker).is_some());
        assert!(
            broker
                .snapshots()
                .iter()
                .all(|worker| worker.incarnation.is_none())
        );
        broker.publish_session_state("sess-1", WorkerState::Running);
        let Some(Frame::Snapshot { worker }) = controller_rx.recv().await else {
            panic!("reader-only snapshot");
        };
        assert!(worker.incarnation.is_none());
    }

    #[tokio::test]
    async fn the_durable_state_view_lists_resident_provider_generations() {
        let view = DurableStateView::default();
        // Nothing to answer with until a broker attaches: retention fails closed.
        assert!(view.resident_provider_generations().is_none());

        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        view.attach(&broker);
        // A legacy launch without a Provider generation contributes nothing.
        assert!(view.resident_provider_generations().unwrap().is_empty());

        let digest = |name: &str| format!("sha256:{}", name.repeat(64));
        // A registered declaration counts even before its worker reports.
        let mut declared = launch.clone();
        declared.session_id = "sess-2".to_owned();
        declared.provider = "claude-code".to_owned();
        declared.provider_generation_digest = digest("a");
        broker.sessions.lock().insert("sess-2".to_owned(), declared);
        // A live worker's self-reported launch counts without a declaration.
        let mut reported = launch;
        reported.provider_generation_digest = digest("b");
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .expect("registered worker")
            .snapshot
            .launch = Some(reported);

        let resident = view.resident_provider_generations().unwrap();
        assert_eq!(
            resident.get("claude-code"),
            Some(&BTreeSet::from([digest("a")]))
        );
        assert_eq!(resident.get("codex"), Some(&BTreeSet::from([digest("b")])));
        assert_eq!(resident.len(), 2);

        drop(broker);
        assert!(view.resident_provider_generations().is_none());
    }

    #[tokio::test]
    async fn resident_named_auth_generation_retention_pins_declarations_workers_and_donors() {
        use crate::provider_account::ProviderAccountId;
        let view = DurableStateView::default();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let other: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        assert!(view.resident_provider_auth_generations(&account).is_none());
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        view.attach(&broker);
        let mut declared = launch.clone();
        declared.provider_account_id = account.clone();
        declared.provider_auth_generation = Some(3);
        declared.provider_credential_auth_generation = Some(5);
        broker.sessions.lock().insert("a".into(), declared.clone());
        declared.provider_account_id = other.clone();
        declared.provider_auth_generation = Some(1);
        declared.provider_credential_auth_generation = None;
        broker.sessions.lock().insert("b".into(), declared);
        let mut reported = launch.clone();
        reported.provider_account_id = account.clone();
        reported.provider_auth_generation = Some(2);
        reported.provider_credential_auth_generation = Some(4);
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .snapshot
            .launch = Some(reported);
        assert_eq!(
            view.resident_provider_auth_generations(&account)
                .unwrap()
                .get(&launch.provider),
            Some(&BTreeSet::from([2, 3, 4, 5])),
        );
        assert_eq!(
            view.resident_provider_auth_generations(&other)
                .unwrap()
                .get(&launch.provider),
            Some(&BTreeSet::from([1])),
        );
        assert!(
            view.resident_provider_auth_generations(&ProviderAccountId::default())
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn the_durable_state_view_reports_counts_and_flags_without_content() {
        let root = tempfile::tempdir().unwrap();
        let view = DurableStateView::default();
        // Empty until a broker attaches.
        assert!(view.status().is_none());

        let (broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        view.attach(&broker);
        // A broker with no durable namespaces reports none of them.
        let bare = view.status().unwrap();
        assert_eq!(bare.schema, 1);
        assert!(bare.deletion_journal.is_none());
        assert!(bare.session_incarnations.is_none());
        assert!(bare.cleanup_continuations.is_none());

        broker.attach_deletion_journal(
            deletions::Journal::open(
                &root.path().join("deletions"),
                deletion_fixture_owner(),
                true,
            )
            .unwrap(),
        );
        broker
            .deletion_journal
            .lock()
            .as_mut()
            .unwrap()
            .mark_deleted("sess-secret-1")
            .unwrap();
        attach_incarnations(&broker, &root.path().join("incarnations"), true);
        broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-secret-2", incarnations::Origin::Minted)
            .unwrap();
        broker.attach_cleanup_continuations(
            cleanups::Store::open(&root.path().join("cleanups"), deletion_fixture_owner()).unwrap(),
        );
        let state = view.status().unwrap();
        let journal = state.deletion_journal.unwrap();
        assert_eq!(
            (journal.writer_enabled, journal.deleted_sessions),
            (true, 1)
        );
        let lineages = state.session_incarnations.unwrap();
        assert_eq!((lineages.writer_enabled, lineages.lineages), (true, 1));
        assert_eq!(state.cleanup_continuations.unwrap().pending, 0);

        // A reader-only build says so, and nothing reported names a Session,
        // lineage value or path.
        *broker.incarnations.lock() = None;
        attach_incarnations(&broker, &root.path().join("incarnations"), false);
        assert!(
            !view
                .status()
                .unwrap()
                .session_incarnations
                .unwrap()
                .writer_enabled
        );
        let text = serde_json::to_string(&view.status().unwrap()).unwrap();
        assert!(!text.contains("sess-") && !text.contains("/"));

        // The view never keeps a broker alive.
        drop(broker);
        assert!(view.status().is_none());
    }

    #[tokio::test]
    async fn a_declaration_mints_one_lineage_and_replays_keep_it() {
        let root = tempfile::tempdir().unwrap();
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        attach_incarnations(&broker, &root.path().join("incarnations"), true);
        let mut adopt = launch.clone();
        adopt.adopt_only = true;
        broker.ensure_session(adopt.clone()).await;
        // A worker already runs, so the first record is an adoption.
        let (first, epoch, origin) = lineage(&broker).expect("lineage minted before adoption");
        assert_eq!((epoch, origin), (1, incarnations::Origin::Adopted));
        broker.ensure_session(adopt).await;
        assert_eq!(lineage(&broker).unwrap().0, first);
        while let Ok(frame) = controller_rx.try_recv() {
            assert!(!matches!(
                frame,
                Frame::CommandAck {
                    accepted: false,
                    ..
                }
            ));
        }

        // A durably deleted ID is refused before any lineage can be created.
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-gone".to_owned());
        let mut gone = launch;
        gone.session_id = "sess-gone".to_owned();
        broker.ensure_session(gone).await;
        assert!(
            broker
                .incarnations
                .lock()
                .as_ref()
                .unwrap()
                .get("sess-gone")
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_failed_reset_fence_takes_the_next_reset_declaration_but_not_a_deletion() {
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        // A reset whose old worker stop was unconfirmed restored the old
        // declaration and kept its tombstone.
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        broker.cancelled_sessions.lock().insert("sess-1".into());
        broker.fence_failed_reset("sess-1", true);
        let declared = |broker: &Broker| broker.sessions.lock()["sess-1"].provider_version.clone();

        // Until the next declaration arrives, a reset would relaunch the
        // superseded one, so it is refused.
        reset_session_for_lease(&broker, "sess-1", "reset-early".into()).await;
        assert!(matches!(
            controller_rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(broker.reset_awaits_declaration("sess-1"));

        // The Controller's next reload declares adopt-only ahead of its reset:
        // stored for that reset, but nothing launches and the fence stays.
        let mut next = launch;
        next.provider_version = "0.2.44".into();
        next.adopt_only = true;
        broker.ensure_session(next.clone()).await;
        assert_eq!(declared(&broker), "0.2.44");
        assert!(!broker.sessions.lock()["sess-1"].adopt_only);
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(!broker.launching.lock().contains("sess-1"));
        assert!(!broker.reset_awaits_declaration("sess-1"));
        while let Ok(frame) = controller_rx.try_recv() {
            assert!(!matches!(
                frame,
                Frame::CommandAck {
                    accepted: false,
                    ..
                }
            ));
        }

        // A launching declaration is still refused by the fence.
        let mut launching = next.clone();
        launching.adopt_only = false;
        launching.provider_version = "0.2.45".into();
        broker.ensure_session(launching).await;
        assert_eq!(declared(&broker), "0.2.44");
        assert!(matches!(
            controller_rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));

        // A deletion's tombstone never takes a declaration.
        broker
            .permanently_deleted_sessions
            .lock()
            .insert("sess-1".into());
        next.provider_version = "0.2.46".into();
        broker.ensure_session(next.clone()).await;
        assert_eq!(declared(&broker), "0.2.44");
        // Nor does a deleted session hibernate, which would lift its tombstone.
        broker
            .hibernate_session("sess-1".into(), "hibernate-1".into(), None)
            .await;
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));

        // Without a cancelled tombstone, permanent deletion alone still refuses.
        broker.cancelled_sessions.lock().remove("sess-1");
        broker.ensure_session(next).await;
        assert_eq!(declared(&broker), "0.2.44");
        // Nor does a reset revive it.
        while controller_rx.try_recv().is_ok() {}
        reset_session_for_lease(&broker, "sess-1", "reset-deleted".into()).await;
        assert!(matches!(
            controller_rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(broker.permanently_deleted("sess-1"));
        assert!(!broker.launching.lock().contains("sess-1"));
    }

    #[tokio::test]
    async fn a_reader_only_build_neither_writes_nor_refuses_launches() {
        let root = tempfile::tempdir().unwrap();
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        attach_incarnations(&broker, &root.path().join("incarnations"), false);
        let mut adopt = launch;
        adopt.adopt_only = true;
        broker.ensure_session(adopt).await;
        assert!(lineage(&broker).is_none());
        assert!(!root.path().join("incarnations/incarnations.json").exists());
        while let Ok(frame) = controller_rx.try_recv() {
            assert!(!matches!(
                frame,
                Frame::CommandAck {
                    accepted: false,
                    ..
                }
            ));
        }
        assert!(broker.workers.lock().contains_key("sess-1"));
    }

    #[tokio::test]
    async fn an_unconfirmed_lineage_refuses_the_launch_without_declaring_it() {
        let root = tempfile::tempdir().unwrap();
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        let namespace = root.path().join("incarnations");
        attach_incarnations(&broker, &namespace, true);
        std::fs::create_dir(namespace.join("incarnations.json")).unwrap();
        broker.sessions.lock().remove("sess-1");
        let mut adopt = launch;
        adopt.adopt_only = true;
        broker.ensure_session(adopt).await;
        let Some(Frame::CommandAck {
            accepted, reason, ..
        }) = controller_rx.recv().await
        else {
            panic!("launch refusal acknowledgement");
        };
        assert!(!accepted);
        assert!(
            reason
                .unwrap()
                .contains("durable Session incarnation was not confirmed")
        );
        assert!(!broker.sessions.lock().contains_key("sess-1"));
    }

    #[tokio::test]
    async fn reset_rotates_before_any_effect_and_refuses_when_unconfirmed() {
        let root = tempfile::tempdir().unwrap();
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        let namespace = root.path().join("incarnations");
        attach_incarnations(&broker, &namespace, true);
        let before = broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-1", incarnations::Origin::Adopted)
            .unwrap();

        // Unconfirmed rotation: old lineage current, nothing stopped or fenced.
        std::fs::remove_file(namespace.join("incarnations.json")).unwrap();
        std::fs::create_dir(namespace.join("incarnations.json")).unwrap();
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-refused".into(),
            },
        )
        .await;
        let Some(Frame::CommandAck {
            accepted, reason, ..
        }) = controller_rx.recv().await
        else {
            panic!("reset refusal acknowledgement");
        };
        assert!(!accepted);
        assert!(
            reason
                .unwrap()
                .contains("durable Session incarnation was not confirmed")
        );
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(broker.workers.lock().contains_key("sess-1"));
        assert!(broker.resetting_sessions.lock().is_empty());
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
        assert_eq!(lineage(&broker).unwrap().0, before);
    }

    #[tokio::test]
    async fn a_confirmed_rotation_starts_a_new_lineage_and_hibernation_keeps_it() {
        let root = tempfile::tempdir().unwrap();
        let (broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, _controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        attach_incarnations(&broker, &root.path().join("incarnations"), true);
        let before = broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-1", incarnations::Origin::Adopted)
            .unwrap();
        broker.rotate_incarnation("sess-1").await.unwrap();
        let (rotated, epoch, origin) = lineage(&broker).unwrap();
        assert_ne!(rotated, before);
        assert_eq!((epoch, origin), (2, incarnations::Origin::Reset));

        let mut idle = broker.snapshots().into_iter().next().expect("worker");
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;
        broker.update_snapshot(idle, 1);
        broker
            .hibernate_session("sess-1".to_owned(), "hibernate-lineage".to_owned(), None)
            .await;
        assert!(!broker.workers.lock().contains_key("sess-1"));
        assert_eq!(lineage(&broker).unwrap().0, rotated);
    }

    #[tokio::test]
    async fn deletion_ends_the_lineage_only_after_the_journal_commit() {
        let root = tempfile::tempdir().unwrap();
        let (broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        broker.attach_deletion_journal(
            deletions::Journal::open(
                &root.path().join("deletions"),
                deletion_fixture_owner(),
                true,
            )
            .unwrap(),
        );
        attach_incarnations(&broker, &root.path().join("incarnations"), true);
        broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-1", incarnations::Origin::Adopted)
            .unwrap();
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "delete-lineage".into(),
            },
        )
        .await;
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(lineage(&broker).is_none());
        while let Ok(frame) = controller_rx.try_recv() {
            assert!(!matches!(
                frame,
                Frame::CommandAck {
                    accepted: false,
                    ..
                }
            ));
        }

        // A rejected journal write leaves the lineage in place.
        let (broker, _launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, _controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        let journal_root = root.path().join("deletions-failing");
        broker.attach_deletion_journal(
            deletions::Journal::open(&journal_root, deletion_fixture_owner(), true).unwrap(),
        );
        std::fs::create_dir(journal_root.join("deletions.json")).unwrap();
        attach_incarnations(&broker, &root.path().join("incarnations-kept"), true);
        broker
            .incarnations
            .lock()
            .as_mut()
            .unwrap()
            .mint("sess-1", incarnations::Origin::Adopted)
            .unwrap();
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "delete-refused".into(),
            },
        )
        .await;
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(lineage(&broker).is_some());
    }

    #[tokio::test]
    async fn a_subagent_stop_reaches_only_a_worker_that_decodes_it() {
        let (broker, _launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        while worker_rx.try_recv().is_ok() {}
        let stop = |command_id: &str| CoreCommand::CancelSubagent {
            session_id: "sess-1".into(),
            command_id: command_id.into(),
            subagent_session_id: "child".into(),
        };
        // An older worker never reports the capability: refuse, never queue.
        handle_core_command(&broker, stop("old")).await;
        let Some(Frame::CommandAck {
            command_id,
            accepted,
            ..
        }) = controller_rx.recv().await
        else {
            panic!("refusal acknowledgement");
        };
        assert_eq!((command_id.as_str(), accepted), ("old", false));
        assert!(worker_rx.try_recv().is_err());

        let mut current = broker.snapshots().into_iter().next().expect("worker");
        current.supports_subagent_cancel = true;
        broker.update_snapshot(current, 1);
        handle_core_command(&broker, stop("new")).await;
        let Ok(Frame::WorkerCommand { command, .. }) = worker_rx.try_recv() else {
            panic!("forwarded subagent stop");
        };
        assert_eq!(
            command,
            WorkerCommand::CancelSubagent {
                command_id: "new".into(),
                subagent_session_id: "child".into(),
            }
        );
    }

    #[tokio::test]
    async fn btw_routes_only_to_the_negotiated_live_worker() {
        use crate::runtime_wire::{BTW_PROTOCOL_VERSION, BtwCapabilities};
        let (broker, _, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (tx, mut controller) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        while worker_rx.try_recv().is_ok() {}
        let ask = |epoch: &str| CoreCommand::BtwAsk {
            session_id: "sess-1".into(),
            worker_epoch: epoch.into(),
            command_id: "cmd".into(),
            request_id: "r".into(),
            conversation_id: "c".into(),
            question: "private".into(),
            history: vec![],
        };
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut("sess-1").unwrap();
            worker.welcomed = true;
            worker.snapshot.btw = Some(BtwCapabilities {
                supported: true,
                streaming: true,
                multi_turn: true,
                cancel: true,
                promote_native: false,
            });
            worker.negotiated_protocol = BTW_PROTOCOL_VERSION - 1;
        }
        handle_core_command(&broker, ask("epoch-1")).await;
        assert!(matches!(
            controller.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .negotiated_protocol = BTW_PROTOCOL_VERSION;
        handle_core_command(&broker, ask("stale")).await;
        assert!(matches!(
            controller.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(worker_rx.try_recv().is_err());
        handle_core_command(&broker, ask("epoch-1")).await;
        assert!(
            matches!(worker_rx.try_recv(),Ok(Frame::WorkerCommand{command:WorkerCommand::BtwAsk{question,..},..}) if question=="private")
        );
    }

    #[tokio::test]
    async fn terminal_stop_routes_only_to_the_exact_worker_with_a_compatible_protocol() {
        let (broker, _launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        while worker_rx.try_recv().is_ok() {}
        let mut target = crate::runtime_wire::worker_task::TerminalTarget {
            worker_epoch: "old".into(),
            owner: "native".into(),
            terminal_id: "terminal".into(),
            assignment_generation: 8,
        };
        let stop = |id: &str, target: &crate::runtime_wire::worker_task::TerminalTarget| {
            CoreCommand::CancelAcpTerminal {
                session_id: "sess-1".into(),
                command_id: id.into(),
                target: target.clone(),
            }
        };
        let protocol = crate::runtime_wire::ACP_TERMINAL_CANCEL_PROTOCOL_VERSION;
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut("sess-1").unwrap();
            worker.welcomed = true;
            worker.negotiated_protocol = protocol;
        }
        handle_core_command(&broker, stop("old-epoch", &target)).await;
        let Some(Frame::CommandAck {
            accepted: false, ..
        }) = controller_rx.recv().await
        else {
            panic!("stale worker must be refused");
        };
        assert!(worker_rx.try_recv().is_err());
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut("sess-1").unwrap();
            target.worker_epoch.clone_from(&worker.epoch);
            worker.negotiated_protocol = protocol - 1;
        }
        handle_core_command(&broker, stop("old-protocol", &target)).await;
        let Some(Frame::CommandAck {
            accepted: false, ..
        }) = controller_rx.recv().await
        else {
            panic!("retained worker protocol must be refused");
        };
        assert!(worker_rx.try_recv().is_err());
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .negotiated_protocol = protocol;
        handle_core_command(&broker, stop("current", &target)).await;
        assert_eq!(
            worker_rx.try_recv().expect("worker command"),
            Frame::WorkerCommand {
                session_id: "sess-1".into(),
                command: WorkerCommand::CancelAcpTerminal {
                    command_id: "current".into(),
                    target,
                },
            }
        );
    }

    #[test]
    fn hibernation_keeps_every_kind_of_unfinished_work() {
        let (broker, _, _) = reconnecting_worker_fixture();
        let mut worker = broker.snapshots().into_iter().next().expect("worker");
        worker.state = WorkerState::Running;
        worker.current_turn_id = None;
        assert_eq!(hibernation::hibernation_refusal(&worker), None);
        worker.pending_permissions = vec!["permission-1".to_owned()];
        assert!(hibernation::hibernation_refusal(&worker).is_some());
        worker.pending_permissions.clear();
        worker.background_tasks = Some(1);
        assert!(hibernation::hibernation_refusal(&worker).is_some());
        worker.background_tasks = Some(0);
        worker.pending_prompt_count = 1;
        assert!(hibernation::hibernation_refusal(&worker).is_some());

        worker.pending_prompt_count = 0;
        worker.reports_worker_pins = true;
        worker.worker_pinned_background_tasks = None;
        assert!(hibernation::hibernation_refusal(&worker).is_some());
        worker.background_tasks = Some(2);
        worker.worker_pinned_background_tasks = Some(0);
        assert_eq!(hibernation::hibernation_refusal(&worker), None);
        worker.worker_pinned_background_tasks = Some(1);
        assert!(hibernation::hibernation_refusal(&worker).is_some());
    }

    #[tokio::test]
    async fn execution_recovery_refuses_relocation_and_observes_existing_replacement() {
        let (broker, mut launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut previous = crate::execution_environment::fixture().decode().unwrap();
        previous.runtime.cwd.clone_from(&launch.cwd);
        previous
            .workspace
            .worktree_id
            .clone_from(&launch.session_id);
        let intent = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "repair-1".into(),
            previous: previous.clone(),
        };
        let record = |b: &crate::execution_environment::BindingV1| {
            crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(b).unwrap(),
            )
        };
        launch.execution_binding = Some(record(&previous));
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch.clone());
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .unwrap()
            .snapshot
            .launch = Some(launch.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        let mut next = previous.clone();
        next.revision += 1;
        next.environment.id = "replacement".into();
        next.environment.incarnation = "replacement".into();
        let mut candidate = launch.clone();
        candidate.execution_binding = Some(record(&next));
        let mut relocated = candidate.clone();
        relocated.cwd = "/another-workspace".into();
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(relocated),
                intent: Box::new(intent.clone()),
                command_id: "bad-recovery".into(),
            },
        )
        .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert_eq!(broker.sessions.lock()[&launch.session_id], launch);
        assert!(worker_rx.try_recv().is_err());
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), candidate.clone());
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .unwrap()
            .snapshot
            .launch = Some(candidate.clone());
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(candidate),
                intent: Box::new(intent),
                command_id: "same-recovery".into(),
            },
        )
        .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck { accepted: true, .. })
        ));
        assert!(matches!(rx.try_recv(), Ok(Frame::Snapshot { .. })));
        assert!(
            worker_rx.try_recv().is_err(),
            "observation must not stop the replacement"
        );
        assert!(
            !broker
                .cancelled_sessions
                .lock()
                .contains(&launch.session_id)
        );
    }

    #[tokio::test]
    async fn execution_recovery_ignores_the_provider_identity_of_an_exited_worker() {
        let (broker, mut launch, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut previous = crate::execution_environment::fixture().decode().unwrap();
        previous.runtime.cwd.clone_from(&launch.cwd);
        previous
            .workspace
            .worktree_id
            .clone_from(&launch.session_id);
        let intent = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "repair-exited".into(),
            previous: previous.clone(),
        };
        let record = |b: &crate::execution_environment::BindingV1| {
            crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(b).unwrap(),
            )
        };
        // The worker process survives with an exited agent launched by an
        // older Provider generation.
        launch.execution_binding = Some(record(&previous));
        launch.provider_version = "3.19.1".into();
        launch.provider_auth_generation = Some(1);
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut(&launch.session_id).unwrap();
            worker.snapshot.state = WorkerState::Exited;
            worker.snapshot.launch = Some(launch.clone());
        }
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        let mut next = previous.clone();
        next.revision += 1;
        next.environment.id = "replacement".into();
        next.environment.incarnation = "replacement".into();
        let mut candidate = launch;
        candidate.execution_binding = Some(record(&next));
        candidate.provider_version = "3.19.25".into();
        candidate.provider_auth_generation = Some(9);
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(candidate),
                intent: Box::new(intent),
                command_id: "exited-recovery".into(),
            },
        )
        .await;
        let mut acked = false;
        while let Ok(frame) = rx.try_recv() {
            acked |= matches!(frame, Frame::CommandAck { .. });
            assert!(
                !matches!(
                    &frame,
                    Frame::CommandAck { accepted: false, reason: Some(reason), .. }
                        if reason == "execution recovery identity changed"
                ),
                "an exited worker's stale identity must not refuse recovery"
            );
        }
        assert!(acked);
    }

    #[tokio::test]
    async fn execution_recovery_of_a_dormant_session_ignores_its_stale_provider_identity() {
        let (broker, mut launch, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut previous = crate::execution_environment::fixture().decode().unwrap();
        previous.runtime.cwd.clone_from(&launch.cwd);
        previous
            .workspace
            .worktree_id
            .clone_from(&launch.session_id);
        let intent = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "repair-dormant".into(),
            previous: previous.clone(),
        };
        let record = |b: &crate::execution_environment::BindingV1| {
            crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(b).unwrap(),
            )
        };
        // Dormant: no worker, and the retained declaration predates later
        // Provider and auth generations.
        broker.workers.lock().remove(&launch.session_id);
        launch.execution_binding = Some(record(&previous));
        launch.provider_version = "3.19.1".into();
        launch.provider_auth_generation = Some(1);
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        let mut next = previous.clone();
        next.revision += 1;
        next.environment.id = "replacement".into();
        next.environment.incarnation = "replacement".into();
        let mut candidate = launch.clone();
        candidate.execution_binding = Some(record(&next));
        candidate.provider_version = "3.19.25".into();
        candidate.provider_auth_generation = Some(9);
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(candidate.clone()),
                intent: Box::new(intent.clone()),
                command_id: "dormant-recovery".into(),
            },
        )
        .await;
        while let Ok(frame) = rx.try_recv() {
            assert!(
                !matches!(
                    &frame,
                    Frame::CommandAck { accepted: false, reason: Some(reason), .. }
                        if reason == "execution recovery identity changed"
                ),
                "a dormant session's recovery must not be refused for a stale identity"
            );
        }
        // Relocation stays refused for a dormant session too.
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch.clone());
        let mut relocated = candidate;
        relocated.cwd = "/another-workspace".into();
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(relocated),
                intent: Box::new(intent),
                command_id: "dormant-relocation".into(),
            },
        )
        .await;
        let mut refused = false;
        while let Ok(frame) = rx.try_recv() {
            refused |= matches!(
                frame,
                Frame::CommandAck {
                    accepted: false,
                    ..
                }
            );
        }
        assert!(refused, "relocation must stay refused");
    }

    #[tokio::test]
    async fn execution_recovery_replaces_a_worker_left_on_an_earlier_lifetime() {
        let (broker, mut launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut previous = crate::execution_environment::fixture().decode().unwrap();
        previous.runtime.cwd.clone_from(&launch.cwd);
        previous
            .workspace
            .worktree_id
            .clone_from(&launch.session_id);
        previous.revision = 2;
        let record = |b: &crate::execution_environment::BindingV1| {
            crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(b).unwrap(),
            )
        };
        // The worker still runs revision 1: an earlier recovery never reset it.
        let mut stale = previous.clone();
        stale.revision = 1;
        stale.environment.id = "first-lifetime".into();
        launch.execution_binding = Some(record(&stale));
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch.clone());
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .unwrap()
            .snapshot
            .launch = Some(launch.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        let mut next = previous.clone();
        next.revision = 3;
        next.environment.id = "third-lifetime".into();
        next.environment.incarnation = "third-incarnation".into();
        let mut candidate = launch.clone();
        candidate.execution_binding = Some(record(&next));
        let intent = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "repair-stale".into(),
            previous: previous.clone(),
        };
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(candidate.clone()),
                intent: Box::new(intent.clone()),
                command_id: "stale-recovery".into(),
            },
        )
        .await;
        while let Ok(frame) = rx.try_recv() {
            assert!(
                !matches!(
                    &frame,
                    Frame::CommandAck { accepted: false, reason: Some(reason), .. }
                        if reason == "execution recovery identity changed"
                ),
                "an earlier lifetime of the same binding must be replaceable"
            );
        }
        // A worker in another workspace is not an earlier lifetime of this one.
        let (broker, mut launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut elsewhere = stale.clone();
        elsewhere.workspace.cwd = "/another-workspace".into();
        launch.execution_binding = Some(record(&elsewhere));
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .unwrap()
            .snapshot
            .launch = Some(launch.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        handle_core_command(
            &broker,
            CoreCommand::RecoverExecutionSession {
                session: Box::new(candidate),
                intent: Box::new(intent),
                command_id: "relocated-recovery".into(),
            },
        )
        .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
    }

    #[test]
    fn reconnecting_worker_rebuilds_broker_launch_state() {
        let (broker, launch, _) = reconnecting_worker_fixture();
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
    }

    #[tokio::test]
    async fn worker_reports_and_adoptions_keep_the_declared_session_extensions() {
        // A worker reports its launch without the Controller's extension
        // switches. Caching that report made a reload relaunch from a
        // declaration MCP launch refuses (2026-11-20, sess-1795152728753).
        let (broker, mut launch, _rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        launch.extensions = Some(crate::runtime_wire::SessionExtensions {
            schema: crate::runtime_wire::SESSION_EXTENSIONS_SCHEMA,
            memory_tools: true,
            memory_recall: false,
            experiment: None,
        });
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let mut report = broker.workers.lock()["sess-1"].snapshot.clone();
        report.last_runtime_seq += 1;
        assert!(report.launch.as_ref().unwrap().extensions.is_none());
        assert!(broker.update_snapshot(report, 1));
        assert_eq!(
            broker.sessions.lock()["sess-1"].extensions,
            launch.extensions
        );
        // A Controller adoption seeded from that report keeps them too.
        let mut adopt = launch.clone();
        adopt.adopt_only = true;
        adopt.extensions = None;
        broker.ensure_session(adopt).await;
        assert_eq!(
            broker.sessions.lock()["sess-1"].extensions,
            launch.extensions
        );
        // An explicit launch declaration remains authoritative.
        let mut explicit = launch.clone();
        explicit.extensions = None;
        broker.ensure_session(explicit).await;
        assert_eq!(broker.sessions.lock()["sess-1"].extensions, None);
    }

    #[test]
    fn worker_snapshot_cannot_rewrite_declared_session_placement() {
        for field in ["session_id", "provider", "account", "cwd", "system", "mcp"] {
            let (broker, launch, mut rx) = reconnecting_worker_fixture();
            let original = broker.workers.lock()["sess-1"].snapshot.clone();
            let mut changed = original.clone();
            changed.last_runtime_seq += 1;
            let metadata = changed.launch.as_mut().expect("launch");
            match field {
                "session_id" => metadata.session_id = "other-session".into(),
                "provider" => metadata.provider = "claude-code".into(),
                "account" => {
                    metadata.provider_account_id =
                        uuid::Uuid::new_v4().to_string().try_into().unwrap()
                }
                "cwd" => metadata.cwd = "/other-worktree".into(),
                "system" => metadata.system = true,
                "mcp" => metadata.mcp_plan = Some(serde_json::from_value(serde_json::json!({"schema":1,"command":"/bin/cowboy","bindings":[{"name":"acme","descriptor":"/private/acme.json"}]})).unwrap()),
                _ => unreachable!(),
            }
            broker.update_snapshot(changed, 1);
            assert_eq!(
                broker.sessions.lock().get("sess-1"),
                Some(&launch),
                "{field}"
            );
            assert_eq!(
                broker.workers.lock()["sess-1"].snapshot,
                original,
                "{field}"
            );
            assert!(matches!(rx.try_recv(), Ok(Frame::Reject { .. })), "{field}");
        }
    }

    #[test]
    fn mcp_worker_snapshot_cannot_erase_plan_or_replace_provider() {
        for keep_declaration in [false, true] {
            for field in ["missing", "plan", "generation"] {
                let (broker, mut launch, mut rx) = reconnecting_worker_fixture();
                launch.mcp_plan = Some(serde_json::from_value(serde_json::json!({"schema":1,"command":"/bin/cowboy","bindings":[{"name":"acme","descriptor":"/private/acme.json"}]})).unwrap());
                broker
                    .workers
                    .lock()
                    .get_mut("sess-1")
                    .unwrap()
                    .snapshot
                    .launch = Some(launch.clone());
                if keep_declaration {
                    broker
                        .sessions
                        .lock()
                        .insert("sess-1".into(), launch.clone());
                } else {
                    broker.sessions.lock().clear();
                }
                let original = broker.workers.lock()["sess-1"].snapshot.clone();
                let mut changed = original.clone();
                match field {
                    "missing" => changed.launch = None,
                    "plan" => changed.launch.as_mut().unwrap().mcp_plan = None,
                    "generation" => {
                        changed.launch.as_mut().unwrap().provider_generation_digest =
                            "replacement".into()
                    }
                    _ => unreachable!(),
                }
                assert!(!broker.update_snapshot(changed, 1), "{field}");
                assert_eq!(broker.workers.lock()["sess-1"].snapshot, original);
                assert!(matches!(rx.try_recv(), Ok(Frame::Reject { .. })));
            }
        }
    }

    #[test]
    fn delegation_launch_survives_machine_arguments_and_rejects_changed_adoption() {
        let (broker, mut launch, mut rx) = reconnecting_worker_fixture();
        launch.delegation_launch = Some(
            serde_json::from_value(serde_json::json!({
                "profile":"executor_v1","codex":{"memory_recall":true,"web_search":"cached"}
            }))
            .unwrap(),
        );
        let mut command = Command::new("/bin/false");
        broker
            .push_launch_identity_args(&mut command, &launch)
            .unwrap();
        let arguments: Vec<_> = command.as_std().get_args().collect();
        assert_eq!(arguments.len(), 2);
        assert_eq!(arguments[0], "--delegation-launch");
        let decoded: crate::runtime_wire::DelegationLaunchSpec =
            serde_json::from_str(arguments[1].to_str().unwrap()).unwrap();
        assert_eq!(Some(decoded), launch.delegation_launch);

        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch.clone());
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .unwrap()
            .snapshot
            .launch = Some(launch.clone());
        let original = broker.workers.lock()[&launch.session_id].snapshot.clone();
        assert!(!broker.launch_adoption_changed(&launch));
        for missing in [true, false] {
            let mut changed = launch.clone();
            if missing {
                changed.delegation_launch = None;
            } else {
                changed.delegation_launch.as_mut().unwrap().codex = None;
            }
            // Even a reload's adopt-only declaration cannot change this
            // immutable creation-time launch profile.
            changed.adopt_only = true;
            assert!(broker.launch_adoption_changed(&changed));
            let mut snapshot = original.clone();
            snapshot.launch = Some(changed);
            assert!(!broker.update_snapshot(snapshot, 1));
            assert!(matches!(rx.try_recv(), Ok(Frame::Reject { .. })));
        }
        let mut snapshot = original.clone();
        snapshot.launch = None;
        assert!(!broker.update_snapshot(snapshot, 1));
        assert_eq!(broker.workers.lock()[&launch.session_id].snapshot, original);
    }

    #[test]
    fn initial_config_preferences_do_not_fence_live_worker_adoption() {
        let (broker, mut launch, mut rx) = reconnecting_worker_fixture();
        let mut previous = launch.clone();
        previous.initial_config_preferences = Some(
            serde_json::from_value(serde_json::json!({
                "model":"old", "reasoning_effort":"low"
            }))
            .unwrap(),
        );
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .unwrap()
            .snapshot
            .launch = Some(previous.clone());
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), previous);
        launch.initial_config_preferences = Some(
            serde_json::from_value(serde_json::json!({
                "model":"new", "reasoning_effort":"high"
            }))
            .unwrap(),
        );
        assert!(!broker.launch_adoption_changed(&launch));
        let old_snapshot = broker.workers.lock()[&launch.session_id].snapshot.clone();
        assert!(worker_launch::same_placement(
            old_snapshot.launch.as_ref().unwrap(),
            &launch
        ));
        broker
            .sessions
            .lock()
            .insert(launch.session_id.clone(), launch);
        let mut snapshot = old_snapshot;
        snapshot.launch.as_mut().unwrap().initial_config_preferences = None;
        assert!(broker.update_snapshot(snapshot, 1));
        assert!(
            broker.sessions.lock()["sess-1"]
                .initial_config_preferences
                .is_none()
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn named_worker_snapshot_cannot_erase_or_replace_its_account() {
        for keep_declaration in [false, true] {
            for field in 0..6 {
                let (broker, mut launch, mut rx) = reconnecting_worker_fixture();
                launch.provider_account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
                broker
                    .workers
                    .lock()
                    .get_mut("sess-1")
                    .unwrap()
                    .snapshot
                    .launch = Some(launch.clone());
                if keep_declaration {
                    broker
                        .sessions
                        .lock()
                        .insert("sess-1".into(), launch.clone());
                    // Verify the declaration alone is enough too.
                    broker
                        .workers
                        .lock()
                        .get_mut("sess-1")
                        .unwrap()
                        .snapshot
                        .launch = None;
                } else {
                    broker.sessions.lock().clear();
                }
                let original = broker.workers.lock()["sess-1"].snapshot.clone();
                let mut changed = original.clone();
                match field {
                    0 => launch.provider_account_id = Default::default(),
                    1 => launch.provider_version = "different".into(),
                    2 => launch.provider_generation_digest = "different".into(),
                    3 => launch.provider_auth_generation = Some(999),
                    4 => launch.provider = "different".into(),
                    _ => {}
                }
                changed.launch = (field != 5).then_some(launch);
                assert!(!broker.update_snapshot(changed, 1));
                assert_eq!(broker.workers.lock()["sess-1"].snapshot, original);
                assert!(matches!(rx.try_recv(), Ok(Frame::Reject { .. })));
                assert_eq!(
                    broker.sessions.lock().contains_key("sess-1"),
                    keep_declaration
                );
            }
        }
    }

    #[test]
    fn stale_snapshot_cannot_reject_the_current_worker() {
        for stale_epoch in [false, true] {
            let (broker, launch, mut rx) = reconnecting_worker_fixture();
            let original = broker.workers.lock()["sess-1"].snapshot.clone();
            let mut stale = original.clone();
            stale.launch.as_mut().expect("launch").cwd = "/stale".into();
            if stale_epoch {
                stale.worker_epoch = "retired-epoch".into();
            }
            broker.update_snapshot(stale, if stale_epoch { 1 } else { 2 });
            assert!(rx.try_recv().is_err());
            assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
            assert_eq!(broker.workers.lock()["sess-1"].snapshot, original);
        }
    }

    #[test]
    fn first_worker_snapshot_cannot_seed_another_session_id() {
        let (broker, _, mut rx) = reconnecting_worker_fixture();
        broker.sessions.lock().clear();
        let mut snapshot = broker.workers.lock()["sess-1"].snapshot.clone();
        snapshot.launch.as_mut().expect("launch").session_id = "other-session".into();
        broker.update_snapshot(snapshot, 1);
        assert!(broker.sessions.lock().is_empty());
        assert!(matches!(rx.try_recv(), Ok(Frame::Reject { .. })));
    }

    #[tokio::test]
    async fn old_worker_snapshot_cannot_undo_staged_workspace_reset() {
        let (broker, mut replacement, mut rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let old = broker.workers.lock()["sess-1"].snapshot.clone();
        let old_launch = old.launch.clone().unwrap();
        replacement.cwd = "/replacement-worktree".into();
        replacement.adopt_only = true;
        broker.ensure_session(replacement.clone()).await;
        replacement.adopt_only = false;
        // R3-H6: an adopt-only workspace reset stages separately from live
        // `broker.sessions`, so the live old worker is not prematurely killed
        // before `StopSession("reset-...")` AND its snapshot cannot overwrite
        // or undo the staged replacement declaration.
        assert!(broker.update_snapshot(old, 1));
        assert!(rx.try_recv().is_err());
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&old_launch));
        assert_eq!(
            broker
                .staged_reset_declarations
                .lock()
                .get("sess-1")
                .map(|staged| &staged.session),
            Some(&replacement)
        );
        assert!(broker.launching.lock().is_empty());
    }

    #[tokio::test]
    async fn deleted_session_refuses_late_adoption_and_launch() {
        let (broker, mut launch, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "delete-1".into(),
            },
        )
        .await;
        for adopt_only in [true, false] {
            launch.adopt_only = adopt_only;
            broker.ensure_session(launch.clone()).await;
            assert!(broker.cancelled_sessions.lock().contains("sess-1"));
            assert!(!broker.sessions.lock().contains_key("sess-1"));
            assert!(!broker.session_states.lock().contains_key("sess-1"));
            assert!(!broker.launching.lock().contains("sess-1"));
            assert!(!broker.awaiting_reconnect.lock().contains("sess-1"));
        }
        let mut refused = 0;
        while let Ok(frame) = rx.try_recv() {
            if let Frame::CommandAck {
                command_id,
                accepted,
                reason,
                ..
            } = frame
                && command_id == "ensure:sess-1"
            {
                assert!(!accepted);
                assert!(reason.expect("refusal reason").contains("deleted"));
                refused += 1;
            }
        }
        assert_eq!(refused, 2);
    }

    #[tokio::test]
    async fn lifecycle_gate_blocks_same_session_adoption_but_not_other_sessions() {
        let (broker, mut launch, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        broker.sessions.lock().clear();
        launch.adopt_only = true;
        let gate = broker.session_lifecycle_gate("sess-1");
        let guard = gate.lock().await;
        let declaration = broker.ensure_session(launch.clone());
        tokio::pin!(declaration);
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(declaration.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        assert!(!broker.sessions.lock().contains_key("sess-1"));
        let mut other = launch.clone();
        other.session_id = "sess-2".into();
        tokio::time::timeout(Duration::from_secs(2), broker.ensure_session(other))
            .await
            .expect("unrelated session proceeds");
        assert!(broker.sessions.lock().contains_key("sess-2"));
        drop(guard);
        tokio::time::timeout(Duration::from_secs(2), declaration)
            .await
            .expect("original declaration proceeds after cleanup fence");
        launch.adopt_only = false;
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
    }

    #[tokio::test]
    async fn queued_delete_wins_over_a_later_launch_declaration() {
        let (broker, mut launch, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        launch.adopt_only = true;
        let gate = broker.session_lifecycle_gate("sess-1");
        let guard = gate.lock().await;
        let deletion = handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "delete-queued".into(),
            },
        );
        let declaration = broker.ensure_session(launch);
        tokio::pin!(deletion, declaration);
        // Poll in order to establish real FIFO lock admission, not a sleep.
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(deletion.as_mut(), cx).is_pending());
            assert!(std::future::Future::poll(declaration.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(guard);
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(deletion, declaration);
        })
        .await
        .expect("queued lifecycle operations finish");
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(!broker.sessions.lock().contains_key("sess-1"));
        assert!(broker.launching.lock().is_empty());
    }

    #[test]
    fn attach_controller_sends_welcome_before_any_live_frame() {
        let (broker, _launch, mut worker_rx) = reconnecting_worker_fixture();
        {
            let mut workers = broker.workers.lock();
            let worker = workers.get_mut("sess-1").expect("worker");
            // Events 6 and 7 were emitted while no Controller was attached.
            worker.snapshot.last_runtime_seq = 7;
            worker.acked_runtime_seq = 5;
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let lease = broker.attach_controller(PROTOCOL_VERSION, &tx);
        broker.send_controller(Frame::Heartbeat);
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::Welcome { controller_epoch, workers, .. })
                if controller_epoch == lease
                    && workers.iter().any(|worker| worker.session_id == "sess-1"
                        && worker.last_runtime_seq == 7)
        ));
        assert!(matches!(rx.try_recv(), Ok(Frame::Heartbeat)));
        let replay = std::iter::from_fn(|| worker_rx.try_recv().ok())
            .find(|frame| matches!(frame, Frame::Replay { .. }));
        assert!(matches!(
            replay,
            Some(Frame::Replay { session_id, after_runtime_seq: 5, .. }) if session_id == "sess-1"
        ));
    }

    #[tokio::test]
    async fn core_ipc_refuses_late_declaration_after_acknowledged_delete() {
        let (broker, mut launch, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        broker.workers.lock().clear();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let lease = broker.install_controller(tx);
        let (mut client, peer) = UnixStream::pair().expect("core IPC pair");
        let (mut reader, _writer) = peer.into_split();
        let handler_broker = Arc::clone(&broker);
        let handler =
            tokio::spawn(async move { handle_core(handler_broker, lease, &mut reader).await });
        write_frame(
            &mut client,
            &Frame::CoreCommand {
                command: CoreCommand::StopSession {
                    session_id: "sess-1".into(),
                    command_id: "delete-ipc".into(),
                },
            },
        )
        .await
        .expect("delete frame");
        assert!(
            matches!(tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await.expect("delete progresses"),
            Some(Frame::CommandAck { command_id, accepted: true, .. })
                if command_id == "delete-ipc")
        );
        launch.adopt_only = true;
        write_frame(
            &mut client,
            &Frame::CoreCommand {
                command: CoreCommand::EnsureSession { session: launch },
            },
        )
        .await
        .expect("late declaration frame");
        assert!(
            matches!(tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await.expect("late declaration answered"),
            Some(Frame::CommandAck { command_id, accepted: false, .. })
                if command_id == "ensure:sess-1")
        );
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(!broker.sessions.lock().contains_key("sess-1"));
        assert!(broker.launching.lock().is_empty());
        drop(client);
        handler.await.expect("core task").expect("core EOF");
    }

    fn deletion_fixture_owner() -> deletions::Owner {
        deletions::Owner {
            machine_id: "fixture-machine".into(),
            service_id: Some("fixture-service".into()),
        }
    }

    #[tokio::test]
    async fn deletion_storage_failure_has_no_stop_or_registry_effect() {
        let root = tempfile::tempdir().expect("journal root");
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        broker.attach_deletion_journal(
            deletions::Journal::open(root.path(), deletion_fixture_owner(), true).unwrap(),
        );
        std::fs::create_dir(root.path().join("deletions.json")).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "delete-storage-failed".into(),
            },
        )
        .await;
        assert!(matches!(rx.try_recv(), Ok(Frame::CommandAck {
            accepted: false, command_id, ..
        }) if command_id == "delete-storage-failed"));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(broker.deleted_session_workspaces.lock().is_empty());
        assert!(worker_rx.try_recv().is_err());
        assert!(broker.check_deletion_journal().is_err());
    }

    #[tokio::test]
    async fn read_only_deletion_reader_preserves_existing_volatile_delete() {
        let root = tempfile::tempdir().expect("journal root");
        let (broker, _, _) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        broker.attach_deletion_journal(
            deletions::Journal::open(root.path(), deletion_fixture_owner(), false).unwrap(),
        );
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "delete-volatile".into(),
            },
        )
        .await;
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert!(!broker.sessions.lock().contains_key("sess-1"));
        assert!(!root.path().join("deletions.json").exists());
    }

    #[tokio::test]
    async fn durable_delete_survives_broker_restart_and_fences_real_ipc() {
        let root = tempfile::tempdir().expect("restart fixture");
        let socket = root.path().join("runtime.sock");
        let journal_root = root.path().join("deletions");
        let (fixture, mut launch, _) = reconnecting_worker_fixture();
        let mut args = fixture.args.clone();
        args.socket = socket.clone();
        args.worktree_root = root.path().join("worktrees").into();
        let journal =
            deletions::Journal::open(&journal_root, deletion_fixture_owner(), true).unwrap();
        let server = tokio::spawn(run_broker(
            args.clone(),
            Some(journal),
            None,
            None,
            DurableStateView::default(),
        ));
        tokio::time::timeout(Duration::from_secs(2), async {
            while !socket.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("writer socket ready");
        let (mut reader, mut writer, _) = connect_peer(&socket, PeerRole::Core, None, None).await;
        write_frame(
            &mut writer,
            &Frame::CoreCommand {
                command: CoreCommand::StopSession {
                    session_id: "sess-1".into(),
                    command_id: "durable-delete".into(),
                },
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), read_frame(&mut reader))
                .await
                .unwrap()
                .unwrap(),
            Some(Frame::CommandAck { accepted: true, .. })
        ));
        assert!(journal_root.join("deletions.json").is_file());
        drop(reader);
        drop(writer);
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
        // Reopen succeeds only after the actual old owner has released its
        // lock. This also tests cancellation of the broker's monitor task.
        let journal = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match deletions::Journal::open(&journal_root, deletion_fixture_owner(), false) {
                    Ok(journal) => break journal,
                    Err(error) if error.to_string().contains("already owned") => {
                        tokio::task::yield_now().await
                    }
                    Err(error) => panic!("cold reader refused: {error}"),
                }
            }
        })
        .await
        .expect("old namespace owner exits");
        assert!(journal.deleted().contains("sess-1"));
        let server = tokio::spawn(run_broker(
            args,
            Some(journal),
            None,
            None,
            DurableStateView::default(),
        ));
        let (deleted_reader, deleted_writer, reply) =
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    match UnixStream::connect(&socket).await {
                        Ok(stream) => {
                            drop(stream);
                            break;
                        }
                        Err(_) => tokio::task::yield_now().await,
                    }
                }
                connect_peer(&socket, PeerRole::Worker, Some("sess-1"), Some("old-epoch")).await
            })
            .await
            .expect("cold worker handshake");
        assert!(matches!(reply, Frame::Reject { reason } if reason.contains("deleted")));
        drop(deleted_reader);
        drop(deleted_writer);
        let (mut reader, mut writer, _) = connect_peer(&socket, PeerRole::Core, None, None).await;
        launch.adopt_only = true;
        write_frame(
            &mut writer,
            &Frame::CoreCommand {
                command: CoreCommand::EnsureSession { session: launch },
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), read_frame(&mut reader))
                .await
                .unwrap()
                .unwrap(),
            Some(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        drop(reader);
        drop(writer);
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn durable_terminal_identity_cannot_be_cleared_by_reset() {
        let root = tempfile::tempdir().expect("journal root");
        let mut journal =
            deletions::Journal::open(root.path(), deletion_fixture_owner(), true).unwrap();
        journal.mark_deleted("sess-1").unwrap();
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        broker.attach_deletion_journal(journal);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        broker
            .reset_session(launch.clone(), "reset-deleted".into())
            .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(broker.cancelled_sessions.lock().contains("sess-1"));
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert!(worker_rx.try_recv().is_err());
    }

    #[test]
    fn worker_snapshot_preserves_release_and_native_thread_updates() {
        let (broker, _, mut rx) = reconnecting_worker_fixture();
        let mut updated = broker.workers.lock()["sess-1"].snapshot.clone();
        let launch = updated.launch.as_mut().expect("launch");
        launch.provider_version = "next".into();
        launch.provider_generation_digest = "next-digest".into();
        launch.agent_session_id = Some("materialized-thread".into());
        launch.context_window = Some(128_000);
        let expected = launch.clone();
        updated.last_runtime_seq += 1;
        broker.update_snapshot(updated.clone(), 1);
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&expected));
        assert_eq!(broker.workers.lock()["sess-1"].snapshot, updated);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn rejected_ipc_snapshot_has_no_controller_or_rollout_effect() {
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        *broker.desired_generation.lock() = "gen-1".into();
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        let original = broker.workers.lock()["sess-1"].snapshot.clone();
        let mut invalid = original.clone();
        invalid.launch.as_mut().expect("launch").cwd = "/other-worktree".into();
        let (peer, mut client) = UnixStream::pair().expect("IPC pair");
        let (mut reader, _writer) = peer.into_split();
        let handler_broker = Arc::clone(&broker);
        let handler = tokio::spawn(async move {
            let observed = handler_broker
                .liveness
                .connect("sess-1", 1, "epoch-1", None, None);
            handle_worker(
                handler_broker,
                1,
                "sess-1",
                "epoch-1",
                &mut reader,
                &observed,
            )
            .await
        });
        write_frame(
            &mut client,
            &Frame::Snapshot {
                worker: Box::new(invalid),
            },
        )
        .await
        .expect("send invalid snapshot");
        // A subsequent frame proves the reader consumed the invalid snapshot;
        // no elapsed-time assumption is needed to assert absence of projection.
        let marker = Frame::CommandAck {
            busy: None,
            session_id: "sess-1".into(),
            command_id: "marker".into(),
            accepted: true,
            reason: None,
        };
        write_frame(&mut client, &marker)
            .await
            .expect("send marker");
        let projected = tokio::time::timeout(Duration::from_secs(2), controller_rx.recv())
            .await
            .expect("IPC progress")
            .expect("controller frame");
        assert_eq!(projected, marker);
        assert!(controller_rx.try_recv().is_err());
        assert!(matches!(worker_rx.try_recv(), Ok(Frame::Reject { .. })));
        assert!(broker.healthy_generations.lock().is_empty());
        assert_eq!(broker.sessions.lock().get("sess-1"), Some(&launch));
        assert_eq!(broker.workers.lock()["sess-1"].snapshot, original);
        drop(client);
        handler.await.expect("handler task").expect("handler EOF");
    }

    #[test]
    fn healthy_fallback_is_not_redrained_until_next_rollout() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-1".to_owned(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: Some("gen-2".to_owned()),
                connection_id: 1,
                tx,
            })
            .expect("register fallback");
        broker.set_desired_generation("gen-2".to_owned(), Some("/bin/false".to_owned()));
        assert!(
            rx.try_recv().is_err(),
            "same rollout must retain its fallback"
        );

        broker.set_desired_generation("gen-3".to_owned(), Some("/bin/false".to_owned()));
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Drain,
                ..
            })
        ));
    }

    #[test]
    fn healthy_generation_releases_matching_provider_fallbacks() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-2".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        for (session_id, provider) in [("sess-codex", "codex"), ("sess-claude", "claude-code")] {
            broker.sessions.lock().insert(
                session_id.to_owned(),
                StartSession {
                    account_scope: None,
                    agent_no: None,
                    session_id: session_id.to_owned(),
                    provider: provider.to_owned(),
                    provider_version: String::new(),
                    provider_generation_digest: String::new(),
                    provider_account_id: crate::provider_account::ProviderAccountId::default(),
                    provider_auth_generation: None,
                    provider_credential_auth_generation: None,
                    provider_behavior: None,
                    cwd: "/work".to_owned(),
                    agent_session_id: None,
                    system: false,
                    context_window: None,
                    auto_compact_token_limit: None,
                    cache_protection: None,
                    generation: "gen-1".to_owned(),
                    fallback_for: Some("gen-2".to_owned()),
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
            );
            broker.pin_fallback(session_id, "gen-1", "gen-2");
        }
        broker.unhealthy_generations.lock().insert(
            ("gen-2".to_owned(), "codex".to_owned()),
            HashSet::from(["sess-failed".to_owned()]),
        );
        let (codex_tx, mut codex_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-codex".to_owned(),
                epoch: "epoch-codex".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: Some("gen-2".to_owned()),
                connection_id: 1,
                tx: codex_tx,
            })
            .expect("register codex fallback");

        assert_eq!(
            broker.rehabilitate_generation("gen-2", "codex"),
            vec!["sess-codex".to_owned()]
        );
        assert!(matches!(
            codex_rx.try_recv(),
            Ok(Frame::WorkerCommand {
                command: WorkerCommand::Drain,
                ..
            })
        ));
        assert!(
            broker
                .workers
                .lock()
                .get("sess-codex")
                .is_some_and(|worker| worker.snapshot.drain_requested)
        );
        assert!(!broker.fallback_pins.lock().contains_key("sess-codex"));
        assert!(!broker.fallback_targets.lock().contains_key("sess-codex"));
        assert!(broker.fallback_pins.lock().contains_key("sess-claude"));
        assert!(broker.fallback_targets.lock().contains_key("sess-claude"));
        assert!(broker.unhealthy_generations.lock().is_empty());

        broker.sessions.lock().insert(
            "sess-late".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-late".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
                fallback_for: Some("gen-2".to_owned()),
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
        );
        let (late_tx, _late_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-late".to_owned(),
                epoch: "epoch-late".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: Some("gen-2".to_owned()),
                connection_id: 2,
                tx: late_tx,
            })
            .expect("register late fallback");
        assert!(!broker.fallback_pins.lock().contains_key("sess-late"));
        let mut late_snapshot = broker
            .workers
            .lock()
            .get("sess-late")
            .expect("late worker")
            .snapshot
            .clone();
        late_snapshot.drain_requested = false;
        late_snapshot.launch = broker.sessions.lock().get("sess-late").cloned();
        broker.update_snapshot(late_snapshot, 2);
        assert!(!broker.fallback_pins.lock().contains_key("sess-late"));
        assert!(broker.unhealthy_generations.lock().is_empty());
        assert!(
            broker
                .workers
                .lock()
                .get("sess-late")
                .is_some_and(|worker| worker.snapshot.drain_requested)
        );
    }

    #[test]
    fn ready_event_rehabilitates_generation_fallbacks() {
        assert_readiness_rehabilitates_generation_fallbacks(RuntimeEvent::Ready {
            agent_session_id: Some("agent-ready".to_owned()),
        });
    }

    #[test]
    fn running_status_rehabilitates_generation_fallbacks() {
        assert_readiness_rehabilitates_generation_fallbacks(RuntimeEvent::Status {
            state: WorkerState::Running,
            detail: None,
        });
    }

    fn assert_readiness_rehabilitates_generation_fallbacks(ready: RuntimeEvent) {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-2".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        broker.sessions.lock().insert(
            "sess-ready".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-ready".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-2".to_owned(),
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
        );
        broker.sessions.lock().insert(
            "sess-fallback".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-fallback".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
                fallback_for: Some("gen-2".to_owned()),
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
        );
        broker.pin_fallback("sess-fallback", "gen-1", "gen-2");
        broker.unhealthy_generations.lock().insert(
            ("gen-2".to_owned(), "codex".to_owned()),
            HashSet::from(["sess-failed".to_owned()]),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-ready".to_owned(),
                epoch: "epoch-ready".to_owned(),
                generation: "gen-2".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .expect("register desired worker");

        assert!(
            broker
                .update_from_event("sess-ready", 99, 1, &ready)
                .is_empty()
        );
        assert!(!broker.unhealthy_generations.lock().is_empty());
        assert_eq!(
            broker.update_from_event("sess-ready", 1, 1, &ready),
            vec!["sess-fallback".to_owned()]
        );
        assert!(broker.unhealthy_generations.lock().is_empty());
        assert!(!broker.fallback_pins.lock().contains_key("sess-fallback"));
        assert!(
            broker
                .healthy_generations
                .lock()
                .contains(&("gen-2".to_owned(), "codex".to_owned()))
        );
        broker.quarantine_generation_if_unproven("gen-2", "codex", "missing-native-thread");
        assert!(broker.unhealthy_generations.lock().is_empty());
    }

    #[test]
    fn known_healthy_generation_is_not_requarantined() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-2".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        broker
            .healthy_generations
            .lock()
            .insert(("gen-2".to_owned(), "codex".to_owned()));

        broker.quarantine_generation_if_unproven("gen-2", "codex", "sess-late-failure");
        assert!(broker.unhealthy_generations.lock().is_empty());

        broker.quarantine_generation_if_unproven("gen-3", "codex", "sess-canary-failure");
        assert_eq!(
            broker
                .unhealthy_generations
                .lock()
                .get(&("gen-3".to_owned(), "codex".to_owned()))
                .cloned(),
            Some(HashSet::from(["sess-canary-failure".to_owned()]))
        );
    }

    #[test]
    fn broker_snapshot_preserves_launch_and_held_prompt_without_worker() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-1".to_owned(),
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".to_owned(),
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
        };
        broker
            .sessions
            .lock()
            .insert("sess-1".to_owned(), launch.clone());
        broker
            .session_states
            .lock()
            .insert("sess-1".to_owned(), WorkerState::Starting);
        broker.queue_pending(
            "sess-1",
            WorkerCommand::Prompt {
                command_id: "cmd-1".to_owned(),
                trace: None,
                turn_id: "turn-1".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "next"})],
                cmid: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        let snapshots = broker.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].launch.as_ref(), Some(&launch));
        assert_eq!(snapshots[0].state, WorkerState::Starting);
        assert_eq!(snapshots[0].pending_prompt_count, 1);
    }

    #[tokio::test]
    async fn adopt_only_rebuilds_registry_without_spawning_an_owner() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .ensure_session(StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-adopt".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: Some("agent-1".to_owned()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
                fallback_for: None,
                adopt_only: true,
                execution_binding: None,
                extensions: None,
                mcp_plan: None,
                native_fork: None,
                subagent_policy: None,
                swarm_policy: None,
                workflow_agent_policy: None,
                delegation_launch: None,
                initial_config_preferences: None,
            })
            .await;

        let sessions = broker.sessions.lock();
        let adopted = sessions.get("sess-adopt").expect("registry entry");
        assert!(!adopted.adopt_only, "launch specs must be normalized");
        assert!(broker.workers.lock().is_empty());
        assert!(broker.launching.lock().is_empty());
    }

    #[tokio::test]
    async fn explicit_revive_recycles_an_attached_terminal_worker() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-current".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (worker_tx, mut worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-terminal".to_owned(),
                epoch: "epoch-terminal".to_owned(),
                generation: "gen-retired".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 41,
                tx: worker_tx,
            })
            .expect("register terminal worker");
        broker
            .workers
            .lock()
            .get_mut("sess-terminal")
            .expect("terminal worker")
            .snapshot
            .state = WorkerState::Exited;
        broker.startup_failures.lock().insert(
            "sess-terminal".to_owned(),
            "stale terminal failure".to_owned(),
        );
        broker
            .replacing
            .lock()
            .insert("sess-terminal".to_owned(), "gen-retired".to_owned());

        broker
            .ensure_session(StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-terminal".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: Some("agent-terminal".to_owned()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-current".to_owned(),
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
            })
            .await;

        assert!(matches!(
            worker_rx.try_recv(),
            Ok(Frame::WorkerCommand {
                session_id,
                command: WorkerCommand::Stop { command_id },
            }) if session_id == "sess-terminal"
                && command_id == "revive-stop-sess-terminal"
        ));
        assert!(
            !broker.workers.lock().contains_key("sess-terminal"),
            "the terminal peer must be fenced before replacement startup"
        );
        assert!(
            broker
                .pending_commands
                .lock()
                .get("sess-terminal")
                .is_none(),
            "the old Stop command must not leak to the replacement worker"
        );
        assert!(
            !broker.startup_failures.lock().contains_key("sess-terminal"),
            "the replacement must not inherit stale startup failure detail"
        );
        assert!(
            !broker.replacing.lock().contains_key("sess-terminal"),
            "explicit revive must take ownership from the stuck rollout"
        );
    }

    #[tokio::test]
    async fn explicit_revive_recycles_a_drain_ready_retired_worker() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-current".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (worker_tx, mut worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-retired".to_owned(),
                epoch: "epoch-retired".to_owned(),
                generation: "gen-retired".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 43,
                tx: worker_tx,
            })
            .expect("register retired worker");
        {
            let mut workers = broker.workers.lock();
            let snapshot = &mut workers
                .get_mut("sess-retired")
                .expect("retired worker")
                .snapshot;
            snapshot.state = WorkerState::Draining;
            snapshot.background_tasks = Some(0);
            snapshot.drain_requested = true;
        }

        broker
            .ensure_session(StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-retired".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: Some("agent-retired".to_owned()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-current".to_owned(),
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
            })
            .await;

        assert!(matches!(
            worker_rx.try_recv(),
            Ok(Frame::WorkerCommand {
                session_id,
                command: WorkerCommand::Stop { command_id },
            }) if session_id == "sess-retired"
                && command_id == "revive-stop-sess-retired"
        ));
        assert!(
            !broker.workers.lock().contains_key("sess-retired"),
            "the drain-ready retired peer must be fenced before replacement startup"
        );
    }

    #[tokio::test]
    async fn adopt_only_keeps_an_attached_terminal_worker_dormant() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-current".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (worker_tx, mut worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-dormant".to_owned(),
                epoch: "epoch-dormant".to_owned(),
                generation: "gen-retired".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 42,
                tx: worker_tx,
            })
            .expect("register dormant worker");
        broker
            .workers
            .lock()
            .get_mut("sess-dormant")
            .expect("dormant worker")
            .snapshot
            .state = WorkerState::Exited;

        broker
            .ensure_session(StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-dormant".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: Some("agent-dormant".to_owned()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-current".to_owned(),
                fallback_for: None,
                adopt_only: true,
                execution_binding: None,
                extensions: None,
                mcp_plan: None,
                native_fork: None,
                subagent_policy: None,
                swarm_policy: None,
                workflow_agent_policy: None,
                delegation_launch: None,
                initial_config_preferences: None,
            })
            .await;

        assert!(worker_rx.try_recv().is_err());
        assert!(broker.workers.lock().contains_key("sess-dormant"));
        assert!(broker.launching.lock().is_empty());
    }

    #[tokio::test]
    async fn explicit_reset_revokes_delete_tombstone_before_relaunch() {
        let temp = tempfile::tempdir().expect("cleanup root");
        let workspace = temp.path().join("sess-reset");
        std::fs::create_dir(&workspace).expect("cleanup workspace");
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-reset".to_owned());
        broker.deleted_session_workspaces.lock().insert(
            "sess-reset".to_owned(),
            DeletedWorkspace {
                workspace: crate::session_workspace::capture_cleanup_workspace(
                    temp.path(),
                    "sess-reset",
                    &workspace,
                )
                .expect("original cleanup workspace"),
                command_id: "delete-before-reset".to_owned(),
            },
        );
        broker.sessions.lock().insert(
            "sess-reset".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-reset".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/work".to_owned(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-reset".to_owned(),
                command_id: "reset-1".to_owned(),
            },
        )
        .await;

        assert!(!broker.cancelled_sessions.lock().contains("sess-reset"));
        assert!(broker.sessions.lock().contains_key("sess-reset"));
        assert!(!broker.resetting_sessions.lock().contains_key("sess-reset"));
        assert!(broker.deleted_session_workspaces.lock().is_empty());
    }

    #[tokio::test]
    async fn reset_cancels_cleanup_before_the_old_worker_disconnects() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-reset-cleanup-race-{}-{}",
            std::process::id(),
            broker_nonce()
        ));
        let worktree_root = root.join("worktrees");
        let workspace = worktree_root.join("sess-reset-race");
        let target = workspace.join("target");
        std::fs::create_dir_all(target.join("debug/deps")).expect("target");
        std::fs::write(target.join(".rustc_info.json"), "{}\n").expect("rustc marker");
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .expect("cache tag");
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: root.join("unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: worktree_root.clone().into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker.sessions.lock().insert(
            "sess-reset-race".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-reset-race".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: workspace.display().to_string(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
        let (worker_tx, _worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-reset-race".to_owned(),
                epoch: "epoch-reset-race".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 11,
                tx: worker_tx,
            })
            .expect("register old worker");
        let old_peer = broker
            .workers
            .lock()
            .get("sess-reset-race")
            .expect("old worker")
            .clone();
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-reset-race".to_owned());
        broker.deleted_session_workspaces.lock().insert(
            "sess-reset-race".to_owned(),
            DeletedWorkspace {
                workspace: crate::session_workspace::capture_cleanup_workspace(
                    &worktree_root,
                    "sess-reset-race",
                    &workspace,
                )
                .expect("original cleanup workspace"),
                command_id: "delete-before-reset".to_owned(),
            },
        );

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-reset-race".to_owned(),
                command_id: "reset-race".to_owned(),
            },
        )
        .await;
        broker
            .worker_disconnected("sess-reset-race".to_owned(), old_peer, None)
            .await;

        assert!(broker.deleted_session_workspaces.lock().is_empty());
        assert!(target.is_dir());
        assert!(broker.sessions.lock().contains_key("sess-reset-race"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cancelled_worker_reconnect_is_rejected_without_a_pre_handshake_command() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-deleted-reconnect".to_owned());
        let (worker_tx, mut worker_rx) = mpsc::unbounded_channel();

        let error = broker
            .register_worker(WorkerRegistration {
                session_id: "sess-deleted-reconnect".to_owned(),
                epoch: "epoch-deleted-reconnect".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 9,
                tx: worker_tx,
            })
            .expect_err("deleted worker must not reconnect");

        assert!(error.to_string().contains("was deleted"));
        assert!(broker.workers.lock().is_empty());
        assert!(
            worker_rx.try_recv().is_err(),
            "handle_peer must send Reject as the first and only handshake response"
        );
    }

    #[tokio::test]
    async fn cancelled_worker_handshake_sends_reject_as_its_first_frame() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-deleted-handshake".to_owned());
        let (mut worker_stream, broker_stream) = UnixStream::pair().expect("worker socket pair");
        let peer_task = tokio::spawn(handle_peer(Arc::clone(&broker), broker_stream));
        write_frame(
            &mut worker_stream,
            &Frame::Hello {
                role: PeerRole::Worker,
                min_protocol: MIN_PROTOCOL_VERSION,
                max_protocol: PROTOCOL_VERSION,
                build: "test".to_owned(),
                session_id: Some("sess-deleted-handshake".to_owned()),
                worker_epoch: Some("epoch-deleted-handshake".to_owned()),
                generation: Some("gen-1".to_owned()),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                outer_machine_protocol: None,
                post_edit_http: false,
                accepted_crashed_drain: None,
                reports_worker_pins: false,
            },
        )
        .await
        .expect("send worker hello");

        let first = tokio::time::timeout(Duration::from_secs(1), read_frame(&mut worker_stream))
            .await
            .expect("worker handshake timeout")
            .expect("read worker handshake")
            .expect("worker handshake response");
        assert!(matches!(
            first,
            Frame::Reject { reason } if reason.contains("was deleted")
        ));
        assert!(
            tokio::time::timeout(Duration::from_secs(1), read_frame(&mut worker_stream))
                .await
                .expect("worker handshake close timeout")
                .expect("read worker handshake close")
                .is_none(),
            "Reject must be the only handshake response"
        );
        peer_task
            .await
            .expect("broker peer task")
            .expect("broker peer result");
    }

    #[tokio::test]
    async fn old_worker_cannot_acquire_named_subscription_session() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".into(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let session: StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "named", "provider": "claude-code", "cwd": "/work",
            "generation": "gen-1", "provider_account_id": uuid::Uuid::new_v4().to_string()
        }))
        .unwrap();
        broker.sessions.lock().insert("named".into(), session);
        let (mut worker, peer) = UnixStream::pair().unwrap();
        let task = tokio::spawn(handle_peer(Arc::clone(&broker), peer));
        write_frame(
            &mut worker,
            &Frame::Hello {
                role: PeerRole::Worker,
                min_protocol: 1,
                max_protocol: 2,
                build: "old-worker".into(),
                session_id: Some("named".into()),
                worker_epoch: Some("old".into()),
                generation: Some("gen-1".into()),
                executable: Some("/bin/false".into()),
                fallback_for: None,
                outer_machine_protocol: None,
                post_edit_http: false,
                accepted_crashed_drain: None,
                reports_worker_pins: false,
            },
        )
        .await
        .unwrap();
        let response = tokio::time::timeout(Duration::from_secs(1), read_frame(&mut worker))
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(response, Some(Frame::Reject { reason }) if reason.contains("launch identity"))
        );
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(broker.workers.lock().is_empty());
        assert!(broker.replacing.lock().is_empty());
        assert!(broker.sessions.lock().contains_key("named"));
    }

    #[tokio::test]
    async fn cancelled_worker_final_event_is_acknowledged_locally() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (peer_tx, mut peer_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-deleted-final-event".to_owned(),
                epoch: "epoch-deleted-final-event".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 11,
                tx: peer_tx,
            })
            .expect("register worker before deletion");
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-deleted-final-event".to_owned());
        broker
            .permanently_deleted_sessions
            .lock()
            .insert("sess-deleted-final-event".to_owned());

        let (mut worker_stream, broker_stream) = UnixStream::pair().expect("worker socket pair");
        let (mut broker_reader, _broker_writer) = broker_stream.into_split();
        let task_broker = Arc::clone(&broker);
        let worker_task = tokio::spawn(async move {
            let observed = task_broker.liveness.connect(
                "sess-deleted-final-event",
                11,
                "epoch-deleted-final-event",
                None,
                None,
            );
            handle_worker(
                task_broker,
                11,
                "sess-deleted-final-event",
                "epoch-deleted-final-event",
                &mut broker_reader,
                &observed,
            )
            .await
        });
        write_frame(
            &mut worker_stream,
            &Frame::WorkerEvent {
                agent_no: None,
                session_id: "sess-deleted-final-event".to_owned(),
                diagnostics: Vec::new(),
                worker_epoch: "epoch-deleted-final-event".to_owned(),
                runtime_seq: 7,
                event: RuntimeEvent::Status {
                    state: WorkerState::Exited,
                    detail: None,
                },
            },
        )
        .await
        .expect("send final worker event");

        let ack = tokio::time::timeout(Duration::from_secs(1), peer_rx.recv())
            .await
            .expect("deleted worker event ACK timeout")
            .expect("deleted worker event ACK channel");
        assert!(matches!(
            ack,
            Frame::Ack {
                session_id,
                worker_epoch,
                runtime_seq: 7,
            } if session_id == "sess-deleted-final-event"
                && worker_epoch == "epoch-deleted-final-event"
        ));
        assert!(broker.current_controller().is_none());

        drop(worker_stream);
        worker_task
            .await
            .expect("worker reader task")
            .expect("worker reader result");
    }

    #[tokio::test]
    async fn resetting_worker_event_is_not_locally_acked_without_controller() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (peer_tx, mut peer_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-reset-no-ctrl".to_owned(),
                epoch: "epoch-reset-no-ctrl".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 12,
                tx: peer_tx,
            })
            .expect("register worker before reset");
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-reset-no-ctrl".to_owned());

        let (mut worker_stream, broker_stream) = UnixStream::pair().expect("worker socket pair");
        let (mut broker_reader, _broker_writer) = broker_stream.into_split();
        let task_broker = Arc::clone(&broker);
        let worker_task = tokio::spawn(async move {
            let observed = task_broker.liveness.connect(
                "sess-reset-no-ctrl",
                12,
                "epoch-reset-no-ctrl",
                None,
                None,
            );
            handle_worker(
                task_broker,
                12,
                "sess-reset-no-ctrl",
                "epoch-reset-no-ctrl",
                &mut broker_reader,
                &observed,
            )
            .await
        });
        write_frame(
            &mut worker_stream,
            &Frame::WorkerEvent {
                agent_no: None,
                session_id: "sess-reset-no-ctrl".to_owned(),
                diagnostics: Vec::new(),
                worker_epoch: "epoch-reset-no-ctrl".to_owned(),
                runtime_seq: 9,
                event: RuntimeEvent::Status {
                    state: WorkerState::Exited,
                    detail: None,
                },
            },
        )
        .await
        .expect("send worker event during reset");

        // Must NOT synthesize a local ACK when not permanently deleted so
        // `acked_runtime_seq` remains 0 for contiguous replay on reconnect.
        assert!(
            tokio::time::timeout(Duration::from_millis(150), peer_rx.recv())
                .await
                .is_err()
        );
        assert_eq!(
            broker
                .workers
                .lock()
                .get("sess-reset-no-ctrl")
                .expect("worker present")
                .acked_runtime_seq,
            0
        );

        drop(worker_stream);
        worker_task
            .await
            .expect("worker reader task")
            .expect("worker reader result");
    }

    #[tokio::test]
    async fn direct_worker_watchdog_reaps_an_unresponsive_process() {
        let workers = Arc::new(Mutex::new(HashMap::new()));
        let mut command = Command::new("sh");
        command.arg("-c").arg("trap '' TERM; while :; do :; done");
        command.kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn().expect("spawn unresponsive worker fixture");
        let pid = child.id().expect("worker fixture pid");
        workers.lock().insert("sess-unresponsive".to_owned(), pid);
        let reaper_workers = Arc::clone(&workers);
        let reaper = tokio::spawn(async move {
            let status = child.wait().await.expect("wait for worker fixture");
            let mut workers = reaper_workers.lock();
            if workers.get("sess-unresponsive").copied() == Some(pid) {
                workers.remove("sess-unresponsive");
            }
            status
        });

        assert!(
            enforce_direct_worker_exit(
                Arc::clone(&workers),
                "sess-unresponsive".to_owned(),
                pid,
                Duration::from_millis(100),
                Duration::from_millis(100),
                Duration::from_secs(1),
            )
            .await,
            "watchdog must observe the exact worker owner exit"
        );
        let status = tokio::time::timeout(Duration::from_secs(1), reaper)
            .await
            .expect("worker reaper timeout")
            .expect("worker reaper task");
        assert!(!status.success());
        assert!(workers.lock().is_empty());
    }

    #[tokio::test]
    async fn deletion_reaps_a_direct_owner_after_its_ipc_peer_disappears() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let mut command = Command::new("sh");
        command.arg("-c").arg("sleep 60");
        command.kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn().expect("spawn disconnected worker fixture");
        let pid = child.id().expect("disconnected worker fixture pid");
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-disconnected-delete".to_owned(), pid);
        let workers = Arc::clone(&broker.direct_worker_pids);
        let reaper = tokio::spawn(async move {
            let status = child.wait().await.expect("wait for disconnected worker");
            if reap_direct_worker_group(&workers, "sess-disconnected-delete", pid).await {
                let mut workers = workers.lock();
                if workers.get("sess-disconnected-delete").copied() == Some(pid) {
                    workers.remove("sess-disconnected-delete");
                }
            }
            status
        });

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-disconnected-delete".to_owned(),
                command_id: "delete-disconnected-owner".to_owned(),
            },
        )
        .await;

        let status = tokio::time::timeout(Duration::from_secs(5), reaper)
            .await
            .expect("direct deletion watchdog timeout")
            .expect("direct deletion reaper");
        assert!(!status.success());
        assert!(broker.direct_worker_pids.lock().is_empty());
    }

    #[tokio::test]
    async fn direct_worker_reaper_terminates_remaining_process_group_descendants() {
        let workers = Arc::new(Mutex::new(HashMap::new()));
        let mut command = Command::new("sh");
        command.arg("-c").arg("trap '' HUP; sleep 60 &");
        command.kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn().expect("spawn worker descendant fixture");
        let pid = child.id().expect("worker descendant fixture pid");
        workers.lock().insert("sess-descendant".to_owned(), pid);
        let status = match tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
            Ok(result) => result.expect("wait for worker descendant fixture"),
            Err(_) => {
                let _ = signal_direct_worker(
                    &workers,
                    "sess-descendant",
                    pid,
                    rustix::process::Signal::KILL,
                );
                panic!("worker fixture leader did not exit");
            }
        };
        assert!(status.success());
        assert!(
            direct_worker_group_exists(pid),
            "fixture must leave a process-group descendant"
        );

        assert!(reap_direct_worker_group(&workers, "sess-descendant", pid).await);
        assert!(!direct_worker_group_exists(pid));
        workers.lock().remove("sess-descendant");
    }

    #[tokio::test]
    async fn direct_worker_replacement_waits_for_the_previous_process_owner() {
        let broker = Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        });
        let mut old_command = Command::new("sh");
        old_command.arg("-c").arg("sleep 0.2");
        old_command.kill_on_drop(true);
        old_command.as_std_mut().process_group(0);
        let mut old_child = old_command.spawn().expect("spawn previous worker fixture");
        let old_pid = old_child.id().expect("previous worker fixture pid");
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-replacement".to_owned(), old_pid);
        let old_workers = Arc::clone(&broker.direct_worker_pids);
        let old_reaper = tokio::spawn(async move {
            old_child.wait().await.expect("wait for previous worker");
            if reap_direct_worker_group(&old_workers, "sess-replacement", old_pid).await {
                let mut workers = old_workers.lock();
                if workers.get("sess-replacement").copied() == Some(old_pid) {
                    workers.remove("sess-replacement");
                }
            }
        });
        let session = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-replacement".to_owned(),
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/tmp".to_owned(),
            agent_session_id: None,
            system: true,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".to_owned(),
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
        };

        let replacement_exit = broker
            .spawn_worker(&session)
            .await
            .expect("spawn replacement after previous owner exits");
        old_reaper.await.expect("previous worker reaper");
        let replacement_status = tokio::time::timeout(Duration::from_secs(1), replacement_exit)
            .await
            .expect("replacement worker exit timeout")
            .expect("replacement worker exit channel")
            .expect("replacement worker wait");
        assert!(!replacement_status.success());
        assert!(broker.direct_worker_pids.lock().is_empty());
    }

    #[tokio::test]
    async fn replacement_before_cleanup_retires_the_original_observation_without_deleting_targets()
    {
        let temp = tempfile::tempdir().expect("cleanup fixture");
        let managed = temp.path().join("worktrees");
        let workspace = managed.join("sess-replaced");
        let original = managed.join("original");
        let write_target = |root: &Path| {
            let target = root.join("target");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::write(target.join(".rustc_info.json"), "{}").unwrap();
            std::fs::write(
                target.join("CACHEDIR.TAG"),
                "Signature: 8a477f597d28d172789f06886806bc55\n",
            )
            .unwrap();
            std::fs::write(target.join("artifact"), "preserve").unwrap();
        };
        write_target(&workspace);
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: temp.path().join("unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: managed.clone().into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .deleted_session_owner_collected
            .store(true, Ordering::Release);
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-replaced".into());
        broker.deleted_session_workspaces.lock().insert(
            "sess-replaced".into(),
            DeletedWorkspace {
                workspace: crate::session_workspace::capture_cleanup_workspace(
                    &managed,
                    "sess-replaced",
                    &workspace,
                )
                .unwrap(),
                command_id: "delete".into(),
            },
        );
        let gate = broker.session_lifecycle_gate("sess-replaced");
        let guard = gate.lock().await;
        broker.cleanup_deleted_session("sess-replaced", "delete");
        std::fs::rename(&workspace, &original).unwrap();
        write_target(&workspace);
        drop(guard);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !broker.deleted_session_workspaces.lock().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("replacement ends cleanup without retry");
        assert!(workspace.join("target/artifact").is_file());
        assert!(original.join("target/artifact").is_file());
        assert!(broker.cancelled_sessions.lock().contains("sess-replaced"));
    }

    #[tokio::test]
    async fn confirmed_process_exit_reclaims_targets_and_preserves_the_worktree() {
        confirmed_process_exit_cleanup_case(false).await;
    }

    #[tokio::test]
    async fn confirmed_process_exit_cleans_routed_storage_without_touching_default_root() {
        confirmed_process_exit_cleanup_case(true).await;
    }

    async fn confirmed_process_exit_cleanup_case(routed: bool) {
        let root = std::env::temp_dir().join(format!(
            "cowboy-deleted-session-cleanup-{}-{}",
            std::process::id(),
            broker_nonce()
        ));
        let worktree_root = root.join(if routed {
            "storage/worktrees/sessions"
        } else {
            "worktrees"
        });
        let workspace = worktree_root.join("sess-delete");
        let target = workspace.join("target");
        std::fs::create_dir_all(target.join("debug/deps")).expect("target");
        std::fs::write(workspace.join("source.rs"), "fn main() {}\n").expect("source");
        std::fs::write(target.join(".rustc_info.json"), "{}\n").expect("rustc marker");
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .expect("cache tag");
        std::fs::write(target.join("debug/deps/libtest.rlib"), "generated\n").expect("artifact");
        let mut roots = crate::session_workspace::WorktreeRoots::single(root.join("worktrees"));
        if routed {
            let source = root.join("source");
            std::fs::create_dir(&source).unwrap();
            std::fs::write(
                root.join("storage/.cowboy-storage"),
                "cowboy-workspace-storage-v1\n",
            )
            .unwrap();
            roots = roots
                .with_storage(vec![
                    format!("{}={}", source.display(), root.join("storage").display())
                        .parse()
                        .unwrap(),
                ])
                .unwrap();
        }
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: root.join("unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: roots,
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .deleted_session_owner_collected
            .store(true, Ordering::Release);
        broker.sessions.lock().insert(
            "sess-delete".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-delete".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: workspace.display().to_string(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-delete".to_owned(),
                command_id: "stop-delete".to_owned(),
            },
        )
        .await;
        for _ in 0..100 {
            // Clearing target contents precedes the asynchronous bookkeeping update.
            // Wait for the cleanup task's completion, not that intermediate step.
            if broker.deleted_session_workspaces.lock().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert!(broker.deleted_session_workspaces.lock().is_empty());
        assert!(target.is_dir());
        assert!(!target.join(".rustc_info.json").exists());
        assert!(!target.join("CACHEDIR.TAG").exists());
        assert!(!target.join("debug/deps/libtest.rlib").exists());
        assert!(workspace.join("source.rs").is_file());
        assert!(workspace.is_dir());
        if routed {
            assert!(!root.join("worktrees").exists());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn broker_disconnect_without_process_exit_proof_preserves_targets() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-connected-session-cleanup-{}-{}",
            std::process::id(),
            broker_nonce()
        ));
        let worktree_root = root.join("worktrees");
        let workspace = worktree_root.join("sess-connected-delete");
        let target = workspace.join("target");
        std::fs::create_dir_all(target.join("debug/deps")).expect("target");
        std::fs::write(workspace.join("source.rs"), "fn main() {}\n").expect("source");
        std::fs::write(target.join(".rustc_info.json"), "{}\n").expect("rustc marker");
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .expect("cache tag");
        std::fs::write(target.join("debug/deps/libtest.rlib"), "generated\n").expect("artifact");
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: root.join("unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: worktree_root.clone().into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker.sessions.lock().insert(
            "sess-connected-delete".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-connected-delete".to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: workspace.display().to_string(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
        let (worker_tx, _worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-connected-delete".to_owned(),
                epoch: "epoch-connected-delete".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 7,
                tx: worker_tx,
            })
            .expect("register worker");

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-connected-delete".to_owned(),
                command_id: "stop-connected-delete".to_owned(),
            },
        )
        .await;

        assert!(target.is_dir(), "connected worker still owns its target");
        let peer = broker
            .remove_worker("sess-connected-delete", 7)
            .expect("registered worker");
        broker
            .worker_disconnected("sess-connected-delete".to_owned(), peer, None)
            .await;
        for _ in 0..100 {
            if broker.deleted_session_workspaces.lock().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert!(broker.deleted_session_workspaces.lock().is_empty());
        assert!(target.is_dir());
        assert!(workspace.join("source.rs").is_file());
        assert!(workspace.is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    fn continuation_broker(root: &Path, collected: bool) -> Arc<Broker> {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: root.join("unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: root.join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .deleted_session_owner_collected
            .store(collected, Ordering::Release);
        // A sibling test may be between fork and exec with an inherited copy of
        // a just-closed namespace lock; only that window is retried.
        broker.attach_deletion_journal(retry_while_owned(|| {
            deletions::Journal::open(&root.join("deletions"), deletion_fixture_owner(), true)
        }));
        broker.attach_cleanup_continuations(retry_while_owned(|| {
            cleanups::Store::open(&root.join("cleanups"), deletion_fixture_owner())
        }));
        broker
    }

    fn retry_while_owned<T>(mut open: impl FnMut() -> Result<T>) -> T {
        for _ in 0..300 {
            match open() {
                Ok(opened) => return opened,
                Err(error) if format!("{error:#}").contains("already owned") => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("opening durable namespace: {error:#}"),
            }
        }
        panic!("durable namespace stayed owned");
    }

    /// Release the durable namespaces as process exit would. Detached tasks may
    /// still hold the broker `Arc`, so waiting for a drop is not deterministic.
    fn end_resident(broker: &Broker) {
        drop(broker.deletion_journal.lock().take());
        drop(broker.cleanup_continuations.lock().take());
    }

    fn write_continuation_target(root: &Path) {
        let target = root.join("target");
        std::fs::create_dir_all(target.join("debug")).unwrap();
        std::fs::write(target.join(".rustc_info.json"), "{}").unwrap();
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        std::fs::write(target.join("debug/artifact"), "generated").unwrap();
    }

    fn pending_continuations(broker: &Broker) -> Vec<String> {
        broker
            .cleanup_continuations
            .lock()
            .as_ref()
            .unwrap()
            .pending()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    async fn wait_for_no_continuations(broker: &Broker) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !pending_continuations(broker).is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("continuation retired");
    }

    fn stop_fixture_session(broker: &Broker, id: &str, cwd: &Path) {
        broker.sessions.lock().insert(
            id.to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: id.to_owned(),
                provider: "codex".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: cwd.display().to_string(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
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
        );
    }

    #[tokio::test]
    async fn accepted_deletion_resumes_cleanup_after_a_resident_restart() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("worktrees/sess-restart");
        write_continuation_target(&workspace);
        std::fs::write(workspace.join("source.rs"), "fn main() {}\n").unwrap();

        // The first resident accepts deletion but has no process-exit proof, so
        // it preserves the artifacts and leaves its continuation pending.
        let first = continuation_broker(temp.path(), false);
        stop_fixture_session(&first, "sess-restart", &workspace);
        let (tx, mut rx) = mpsc::unbounded_channel();
        first.install_controller(tx);
        handle_core_command(
            &first,
            CoreCommand::StopSession {
                session_id: "sess-restart".into(),
                command_id: "delete-restart".into(),
            },
        )
        .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck { accepted: true, .. })
        ));
        assert_eq!(pending_continuations(&first), ["sess-restart"]);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(workspace.join("target/debug/artifact").is_file());
        drop(rx);
        end_resident(&first);

        // The next resident reads the committed deletion and continuation.
        let second = continuation_broker(temp.path(), true);
        assert!(second.cancelled_sessions.lock().contains("sess-restart"));
        assert_eq!(pending_continuations(&second), ["sess-restart"]);
        second.resume_cleanup_continuations();
        wait_for_no_continuations(&second).await;
        assert!(workspace.join("target").is_dir());
        assert!(!workspace.join("target/debug/artifact").exists());
        assert!(!workspace.join("target/CACHEDIR.TAG").exists());
        assert!(workspace.join("source.rs").is_file());
        assert!(second.deleted_session_workspaces.lock().is_empty());
        end_resident(&second);

        // Completion is durable: a later resident has nothing to resume.
        let third = continuation_broker(temp.path(), true);
        assert!(pending_continuations(&third).is_empty());
    }

    #[tokio::test]
    async fn a_failing_resumed_cleanup_releases_its_handles_and_keeps_the_nomination() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("worktrees/sess-stuck");
        write_continuation_target(&workspace);
        let first = continuation_broker(temp.path(), false);
        stop_fixture_session(&first, "sess-stuck", &workspace);
        handle_core_command(
            &first,
            CoreCommand::StopSession {
                session_id: "sess-stuck".into(),
                command_id: "delete-stuck".into(),
            },
        )
        .await;
        assert_eq!(pending_continuations(&first), ["sess-stuck"]);
        end_resident(&first);

        // A launch that never settles makes every attempt fail closed.
        let second = continuation_broker(temp.path(), true);
        *second.cleanup_retry.lock() = (3, Duration::from_millis(10));
        second.launching.lock().insert("sess-stuck".to_owned());
        second.resume_cleanup_continuations();
        // First the resumed Session must actually hold its workspace (each
        // attempt waits out the launch timeout), then release it by giving up.
        tokio::time::timeout(Duration::from_secs(10), async {
            while second.deleted_session_workspaces.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("resume holds the workspace while attempting");
        tokio::time::timeout(Duration::from_secs(30), async {
            while !second.deleted_session_workspaces.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bounded retries release the retained workspace");
        // Nothing was removed, and the durable record still names the root.
        assert!(workspace.join("target/debug/artifact").is_file());
        assert_eq!(pending_continuations(&second), ["sess-stuck"]);
        end_resident(&second);

        // The next resident, with the obstruction gone, completes it.
        let third = continuation_broker(temp.path(), true);
        third.resume_cleanup_continuations();
        wait_for_no_continuations(&third).await;
        assert!(!workspace.join("target/debug/artifact").exists());
    }

    #[tokio::test]
    async fn an_expired_cleanup_budget_is_retried_not_retired_as_a_change() {
        let temp = tempfile::tempdir().unwrap();
        let managed = temp.path().join("worktrees");
        let workspace = managed.join("sess-slow");
        write_continuation_target(&workspace);
        let broker = continuation_broker(temp.path(), true);
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-slow".to_owned());
        broker.deleted_session_workspaces.lock().insert(
            "sess-slow".to_owned(),
            DeletedWorkspace {
                workspace: crate::session_workspace::capture_cleanup_workspace(
                    &managed,
                    "sess-slow",
                    &workspace,
                )
                .unwrap()
                .with_removal_budget(Duration::ZERO),
                command_id: "delete".into(),
            },
        );
        let task = broker.cleanup_deleted_session("sess-slow", "delete");
        // Long enough for the first failing pass, short of its one-second backoff.
        tokio::time::sleep(Duration::from_millis(400)).await;
        // The workspace stays registered and the task keeps retrying: a spent
        // budget is neither a root nor a target change, so cleanup is not retired.
        assert!(!task.is_finished());
        assert!(
            broker
                .deleted_session_workspaces
                .lock()
                .contains_key("sess-slow")
        );
        assert!(workspace.join("target/debug/artifact").is_file());
        assert!(workspace.join("target/CACHEDIR.TAG").is_file());
        task.abort();
    }

    #[tokio::test]
    async fn replaced_root_retires_the_continuation_without_touching_either_tree() {
        let temp = tempfile::tempdir().unwrap();
        let managed = temp.path().join("worktrees");
        let workspace = managed.join("sess-swapped");
        write_continuation_target(&workspace);
        let first = continuation_broker(temp.path(), false);
        stop_fixture_session(&first, "sess-swapped", &workspace);
        handle_core_command(
            &first,
            CoreCommand::StopSession {
                session_id: "sess-swapped".into(),
                command_id: "delete-swapped".into(),
            },
        )
        .await;
        assert_eq!(pending_continuations(&first), ["sess-swapped"]);
        end_resident(&first);

        // While no resident is running the root is replaced by a new object.
        std::fs::rename(&workspace, managed.join("original")).unwrap();
        write_continuation_target(&workspace);

        let second = continuation_broker(temp.path(), true);
        second.resume_cleanup_continuations();
        wait_for_no_continuations(&second).await;
        assert!(workspace.join("target/debug/artifact").is_file());
        assert!(managed.join("original/target/debug/artifact").is_file());
    }

    #[tokio::test]
    async fn missing_or_linked_root_retires_and_foreign_nomination_is_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let managed = temp.path().join("worktrees");
        let kept = temp.path().join("kept");
        write_continuation_target(&kept);
        std::fs::create_dir_all(&managed).unwrap();
        let identity = |dir: &Path| {
            crate::session_workspace::capture_cleanup_workspace(
                dir.parent().unwrap(),
                dir.file_name().unwrap().to_str().unwrap(),
                dir,
            )
            .unwrap()
            .root_identity()
            .unwrap()
        };
        let gone = managed.join("sess-gone");
        std::fs::create_dir_all(&gone).unwrap();
        let gone_identity = identity(&gone);
        std::fs::remove_dir_all(&gone).unwrap();
        let linked = managed.join("sess-linked");
        std::fs::create_dir_all(&linked).unwrap();
        let linked_identity = identity(&linked);
        std::fs::remove_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(&kept, &linked).unwrap();
        let foreign = managed.join("sess-foreign");
        write_continuation_target(&foreign);
        let foreign_identity = identity(&foreign);

        let broker = continuation_broker(temp.path(), true);
        {
            let mut journal = broker.deletion_journal.lock();
            let journal = journal.as_mut().unwrap();
            journal.mark_deleted("sess-gone").unwrap();
            journal.mark_deleted("sess-linked").unwrap();
        }
        {
            let mut store = broker.cleanup_continuations.lock();
            let store = store.as_mut().unwrap();
            store.record("sess-gone", gone_identity).unwrap();
            store.record("sess-linked", linked_identity).unwrap();
            // No committed terminal deletion names this Session.
            store.record("sess-foreign", foreign_identity).unwrap();
        }
        broker
            .cancelled_sessions
            .lock()
            .extend(["sess-gone".to_owned(), "sess-linked".to_owned()]);
        broker.resume_cleanup_continuations();
        tokio::time::timeout(Duration::from_secs(10), async {
            while pending_continuations(&broker) != ["sess-foreign"] {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both observed-gone roots retire");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(pending_continuations(&broker), ["sess-foreign"]);
        assert!(foreign.join("target/debug/artifact").is_file());
        assert!(kept.join("target/debug/artifact").is_file());
    }

    #[tokio::test]
    async fn reader_only_or_unavailable_namespace_keeps_deletion_working() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("worktrees/sess-no-store");
        write_continuation_target(&workspace);
        let broker = continuation_broker(temp.path(), false);
        *broker.cleanup_continuations.lock() = None;
        stop_fixture_session(&broker, "sess-no-store", &workspace);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-no-store".into(),
                command_id: "delete-no-store".into(),
            },
        )
        .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck { accepted: true, .. })
        ));
        assert!(broker.cancelled_sessions.lock().contains("sess-no-store"));
        broker.resume_cleanup_continuations();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(workspace.join("target/debug/artifact").is_file());
        assert!(!temp.path().join("cleanups/cleanups.json").exists());
    }

    #[tokio::test]
    async fn deleted_launch_does_not_quarantine_the_worker_generation() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-2".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker
            .cancelled_sessions
            .lock()
            .insert("sess-deleted".to_owned());

        let error = broker
            .spawn_with_fallback(
                StartSession {
                    account_scope: None,
                    agent_no: None,
                    session_id: "sess-deleted".to_owned(),
                    provider: "codex".to_owned(),
                    provider_version: String::new(),
                    provider_generation_digest: String::new(),
                    provider_account_id: crate::provider_account::ProviderAccountId::default(),
                    provider_auth_generation: None,
                    provider_credential_auth_generation: None,
                    provider_behavior: None,
                    cwd: "/work".to_owned(),
                    agent_session_id: None,
                    system: false,
                    context_window: None,
                    auto_compact_token_limit: None,
                    cache_protection: None,
                    generation: "gen-2".to_owned(),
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
                Some("gen-1".to_owned()),
            )
            .await
            .expect_err("deleted launch must stop");

        assert!(error.to_string().contains("deleted during launch"));
        assert!(broker.unhealthy_generations.lock().is_empty());
        assert!(broker.fallback_pins.lock().is_empty());
        assert!(broker.fallback_targets.lock().is_empty());
    }

    #[tokio::test]
    async fn named_cutover_falls_back_only_to_its_own_retired_generation() {
        let temp = tempfile::tempdir().unwrap();
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-2".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::new(
                crate::machine_plugins::MachinePluginStore::new(
                    temp.path(),
                    crate::machine_protocol::Platform::Linux,
                    "x86_64".into(),
                )
                .unwrap(),
            ),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        *broker.previous_generation.lock() = Some("gen-machine".to_owned());
        let named = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-named".to_owned(),
            provider: "claude-code".to_owned(),
            provider_version: "1".to_owned(),
            provider_generation_digest: "digest".to_owned(),
            provider_account_id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
            provider_auth_generation: Some(7),
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-2".to_owned(),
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
        };

        // A fresh launch never tries the Machine's previous generation.
        let error = broker
            .spawn_with_fallback(named.clone(), None)
            .await
            .expect_err("no Provider generation is installed");
        assert!(!format!("{error:#}").contains("fallback after generation launch failed"));
        assert!(broker.fallback_pins.lock().is_empty());

        // A cutover retries the generation that served this exact session.
        let error = broker
            .spawn_with_fallback(named, Some("gen-1".to_owned()))
            .await
            .expect_err("no Provider generation is installed");
        assert!(format!("{error:#}").contains("fallback after generation launch failed"));
        assert_eq!(
            broker
                .fallback_pins
                .lock()
                .get("sess-named")
                .map(String::as_str),
            Some("gen-1")
        );
        assert_eq!(
            broker
                .fallback_targets
                .lock()
                .get("sess-named")
                .map(String::as_str),
            Some("gen-2")
        );
    }

    #[tokio::test]
    async fn deletion_retracts_only_its_generation_failure() {
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-2".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        broker.unhealthy_generations.lock().insert(
            ("gen-2".to_owned(), "codex".to_owned()),
            HashSet::from(["sess-deleted".to_owned(), "sess-live".to_owned()]),
        );

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-deleted".to_owned(),
                command_id: "delete-1".to_owned(),
            },
        )
        .await;

        assert_eq!(
            broker
                .unhealthy_generations
                .lock()
                .get(&("gen-2".to_owned(), "codex".to_owned()))
                .cloned(),
            Some(HashSet::from(["sess-live".to_owned()]))
        );
    }

    #[tokio::test]
    async fn worker_replay_survives_controller_reconnect() {
        let socket = test_socket();
        let task = tokio::spawn(run(MachineBrokerArgs {
            socket: socket.clone(),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".to_owned(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: test_provider_store(),
            worktree_root: PathBuf::from("/tmp/unused-worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(100),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        for _ in 0..100 {
            if socket.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        let (mut core_reader, core_writer, welcome) =
            connect_peer(&socket, PeerRole::Core, None, None).await;
        assert!(matches!(welcome, Frame::Welcome { .. }));
        let (mut worker_reader, mut worker_writer, welcome) =
            connect_peer(&socket, PeerRole::Worker, Some("sess-1"), Some("epoch-1")).await;
        assert!(matches!(welcome, Frame::Welcome { .. }));
        write_frame(
            &mut worker_writer,
            &Frame::Snapshot {
                worker: Box::new(WorkerSnapshot {
                    agent_no: None,
                    session_id: "sess-1".to_owned(),
                    worker_epoch: "epoch-1".to_owned(),
                    generation: "gen-1".to_owned(),
                    executable: Some("/bin/false".to_owned()),
                    launch: None,
                    state: WorkerState::Busy,
                    agent_session_id: Some("agent-1".to_owned()),
                    native_thread_materialized: None,
                    current_turn_id: Some("turn-1".to_owned()),
                    supports_current_turn: false,
                    delivery_controls: crate::runtime_wire::DeliveryControls::default(),
                    btw: None,
                    wrap_up_steering: false,
                    supports_subagent_cancel: false,
                    last_runtime_seq: 1,
                    pending_permissions: Vec::new(),
                    config_options: None,
                    context_used: None,
                    context_size: None,
                    pending_prompt_count: 0,
                    drain_requested: false,
                    exit_detail: None,
                    background_tasks: None,
                    reports_worker_pins: false,
                    worker_pinned_background_tasks: None,
                    native_cycle_id: None,
                    native_cycle_active: false,
                    incarnation: None,
                    account_unit: None,
                    uncertain_effect: None,
                    crashed_drain_active: false,
                }),
            },
        )
        .await
        .expect("send snapshot");
        assert!(matches!(
            read_frame(&mut core_reader).await.expect("snapshot read"),
            Some(Frame::Snapshot { .. })
        ));
        let event = Frame::WorkerEvent {
            agent_no: None,
            diagnostics: Vec::new(),
            session_id: "sess-1".to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            runtime_seq: 1,
            event: RuntimeEvent::Update {
                update: serde_json::json!({"sessionUpdate": "agent_message_chunk"}),
                cmid: None,
            },
        };
        write_frame(&mut worker_writer, &event)
            .await
            .expect("send event");
        assert_eq!(
            read_frame(&mut core_reader).await.expect("event read"),
            Some(event.clone())
        );

        drop(core_reader);
        drop(core_writer);
        let (mut next_core_reader, mut next_core_writer, welcome) =
            connect_peer(&socket, PeerRole::Core, None, None).await;
        assert!(matches!(welcome, Frame::Welcome { workers, .. } if workers.len() == 1));
        let replay = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read_frame(&mut worker_reader),
        )
        .await
        .expect("replay timeout")
        .expect("replay read")
        .expect("replay frame");
        // The departed Controller read event 1 but never acknowledged it, so
        // the next one must receive it again.
        assert!(matches!(
            replay,
            Frame::Replay {
                session_id,
                worker_epoch,
                after_runtime_seq: 0,
            } if session_id == "sess-1" && worker_epoch == "epoch-1"
        ));
        write_frame(&mut worker_writer, &event)
            .await
            .expect("replay event");
        assert_eq!(
            read_frame(&mut next_core_reader)
                .await
                .expect("replayed event read"),
            Some(event)
        );
        write_frame(
            &mut next_core_writer,
            &Frame::Ack {
                session_id: "sess-1".to_owned(),
                worker_epoch: "epoch-1".to_owned(),
                runtime_seq: 1,
            },
        )
        .await
        .expect("core ack");
        assert!(matches!(
            read_frame(&mut worker_reader)
                .await
                .expect("worker ack read"),
            Some(Frame::Ack { runtime_seq: 1, .. })
        ));

        task.abort();
        let _ = tokio::fs::remove_file(socket).await;
    }

    #[tokio::test]
    async fn delete_session_preserves_antigravity_conversation_artifacts_before_confirmed_exit() {
        let root = tempfile::tempdir().unwrap();
        let provider_store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                &root.path().join("providers"),
                crate::machine_protocol::Platform::Linux,
                "x86_64".to_owned(),
            )
            .unwrap(),
        );
        let account_id =
            crate::provider_account::ProviderAccountId::try_from(uuid::Uuid::new_v4().to_string())
                .unwrap();
        let native_id = "11111111-2222-3333-4444-555555555555";
        let scoped = provider_store.for_account(&account_id).unwrap();
        let agy_root = scoped
            .auth_watch_root()
            .join("antigravity")
            .join("native")
            .join("home")
            .join(".gemini")
            .join("antigravity-cli");
        let conv_dir = agy_root.join("conversations");
        let ann_dir = agy_root.join("annotations");
        let brain_dir = agy_root.join("brain").join(native_id);
        std::fs::create_dir_all(&conv_dir).unwrap();
        std::fs::create_dir_all(&ann_dir).unwrap();
        std::fs::create_dir_all(&brain_dir).unwrap();
        let db = conv_dir.join(format!("{native_id}.db"));
        let wal = conv_dir.join(format!("{native_id}.db-wal"));
        let shm = conv_dir.join(format!("{native_id}.db-shm"));
        let ann = ann_dir.join(format!("{native_id}.pbtxt"));
        let note = brain_dir.join("note.md");
        for path in [&db, &wal, &shm, &ann, &note] {
            std::fs::write(path, b"live-state").unwrap();
        }

        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store,
            worktree_root: root.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (controller_tx, _controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        let (worker_tx, mut worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-agy-1".to_owned(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 1,
                tx: worker_tx,
            })
            .expect("register worker");
        let launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-agy-1".to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: account_id,
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: Some(native_id.to_owned()),
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".to_owned(),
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
        };
        broker
            .sessions
            .lock()
            .insert("sess-agy-1".to_owned(), launch);

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-agy-1".into(),
                command_id: "delete-1".into(),
            },
        )
        .await;

        let stop_frame = worker_rx.try_recv().expect("worker Stop routed");
        assert!(matches!(
            stop_frame,
            Frame::WorkerCommand {
                session_id,
                command: WorkerCommand::Stop { command_id },
            } if session_id == "sess-agy-1" && command_id == "delete-1"
        ));
        for path in [&db, &wal, &shm, &ann, &note] {
            assert!(
                path.exists(),
                "Antigravity artifact {} must not be unlinked before confirmed writer exit and Controller refcount",
                path.display()
            );
        }
        // Confirm the fixture files live at the exact location the low-level
        // helper targets so the assertion above is non-vacuous.
        scoped
            .purge_antigravity_conversation_confined(native_id)
            .unwrap();
        for path in [&db, &wal, &shm, &ann, &note] {
            assert!(!path.exists(), "helper targets {}", path.display());
        }
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn portable_service_vault_cross_release_adoption_and_spawn_carry_succeed_in_broker() {
        use base64::Engine as _;
        use chacha20poly1305::{
            Key, XChaCha20Poly1305, XNonce,
            aead::{Aead as _, KeyInit as _, Payload},
        };
        use cowboy_plugin_sdk::{
            PluginArtifactFormat, PluginArtifactProbe, PluginComponentKind, PluginManifest,
            PluginPackage, PluginPayload, PluginRelease, PluginRuntimeArtifacts,
            ReleasedPluginComponent,
        };
        use cowboy_provider_sdk::PlatformTarget;
        use sha2::{Digest as _, Sha256};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use x25519_dalek::{PublicKey, StaticSecret};

        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(
            crate::machine_plugins::MachinePluginStore::new(
                &root.path().join("machine"),
                crate::machine_protocol::Platform::Linux,
                "x86_64".into(),
            )
            .unwrap(),
        );
        let accepting = root.path().join("accepting-worker");
        std::fs::write(&accepting, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&accepting, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        store.set_worker_command(accepting);

        let script = b"#!/bin/sh\necho 1.0.0\n";
        let script_digest = format!("sha256:{:x}", Sha256::digest(script));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let body = script;
                tokio::spawn(async move {
                    let mut buf = [0_u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                });
            }
        });

        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let install_version = |version: &str| {
            let mut source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
                include_str!("../../../plugins/matrix-pi-deepseek/provider.json"),
            )
            .unwrap();
            source.version = version.to_owned();
            let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
            let mut manifest: PluginManifest = serde_json::from_str(include_str!(
                "../../../plugins/matrix-pi-deepseek/plugin.json"
            ))
            .unwrap();
            manifest.version = version.to_owned();
            let component_release = manifest.component_release.clone();
            let plugin_package = PluginPackage::new(
                manifest,
                component_release.clone(),
                PluginPayload::AgentProvider(Box::new(package.clone())),
            )
            .unwrap();
            let bytes = plugin_package.canonical_bytes().unwrap();
            let runtime_artifacts: Vec<PluginRuntimeArtifacts> = package
                .manifest
                .runtime
                .platforms
                .iter()
                .map(|target| PluginRuntimeArtifacts {
                    os: target.os.clone(),
                    architecture: target.architecture.clone(),
                    components: target
                        .private_components
                        .iter()
                        .map(|component| ReleasedPluginComponent {
                            kind: match component.kind {
                                cowboy_provider_sdk::PrivateComponentKind::ProviderCli => {
                                    PluginComponentKind::AgentCli
                                }
                                cowboy_provider_sdk::PrivateComponentKind::ProviderAdapter => {
                                    PluginComponentKind::AgentAdapter
                                }
                                cowboy_provider_sdk::PrivateComponentKind::ProviderGateway => {
                                    PluginComponentKind::AgentGateway
                                }
                                cowboy_provider_sdk::PrivateComponentKind::AcpRuntime => {
                                    PluginComponentKind::AcpRuntime
                                }
                            },
                            slot: component.slot.clone(),
                            dependency: component.dependency.clone(),
                            version: package
                                .manifest
                                .runtime
                                .dependencies
                                .iter()
                                .find(|dep| dep.id == component.dependency)
                                .unwrap()
                                .version
                                .clone(),
                            command: component.command.clone(),
                            artifact_url: format!("http://{addr}/runtime"),
                            artifact_digest: script_digest.clone(),
                            artifact_format: PluginArtifactFormat::Raw,
                            entrypoint: None,
                            probe: PluginArtifactProbe {
                                args: vec!["--version".to_owned()],
                                timeout_ms: 1_000,
                            },
                        })
                        .collect(),
                })
                .collect();
            let mut release = PluginRelease {
                release_schema: plugin_package.minimum_release_schema(),
                plugin_id: package.manifest.id.clone(),
                plugin_version: package.manifest.version.clone(),
                plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
                package_digest: PluginPackage::artifact_digest(&bytes),
                artifact_digest: String::new(),
                artifact_url: "https://example.invalid/deepseek.cowboy-plugin".to_owned(),
                publisher: package.manifest.publisher.clone(),
                contract_fingerprint: plugin_package.contract_fingerprint.clone(),
                component_release,
                host_bundle_digest: None,
                signature: String::new(),
                supported_platforms: package
                    .manifest
                    .runtime
                    .platforms
                    .iter()
                    .map(|p| PlatformTarget {
                        os: p.os.clone(),
                        architecture: p.architecture.clone(),
                    })
                    .collect(),
                runtime_artifacts,
            };
            release.artifact_digest = release.computed_artifact_digest().unwrap();
            release.signature = publisher
                .sign_namespaced(
                    cowboy_plugin_sdk::PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
                    &release.proof(),
                )
                .unwrap();
            let desired = crate::machine_protocol::DesiredPlugin {
                release,
                package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                publisher_public_key: publisher.public_key().to_owned(),
                host_bundle_base64: None,
            };
            (package, desired)
        };

        let (pkg_old, desired_old) = install_version("3.6.56");
        let (pkg_new, desired_new) = install_version("3.6.58");
        let inv_old = store.install(&desired_old).await.unwrap();
        let inv_new = store.install(&desired_new).await.unwrap();
        server.abort();

        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("service"))
                .unwrap();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: pkg_old.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".to_owned(),
            values: BTreeMap::from([(
                "api_key".to_owned(),
                base64::engine::general_purpose::STANDARD.encode("sk-broker-test"),
            )]),
        };
        let seal = |action: crate::machine_protocol::ProviderAuthAction, auth_generation: u64| {
            let recipient: [u8; 32] = base64::engine::general_purpose::STANDARD
                .decode(scoped.encryption_public_key())
                .unwrap()
                .try_into()
                .unwrap();
            let ephemeral = StaticSecret::from([21_u8; 32]);
            let shared = ephemeral.diffie_hellman(&PublicKey::from(recipient));
            let key = crate::machine_plugins::derive_seal_key(shared.as_bytes());
            let nonce = [23_u8; 24];
            let mut env =
                crate::machine_protocol::SealedProviderAuth {
                    envelope_schema: 2,
                    account_id: account.clone(),
                    provider_id: pkg_old.manifest.id.clone(),
                    auth_generation,
                    auth_contract_fingerprint:
                        crate::provider_account::portable_contract::fingerprint(&pkg_old).unwrap(),
                    projection_schema: pkg_old.manifest.authentication.projection_schema.clone(),
                    action: action.clone(),
                    ephemeral_public_key: base64::engine::general_purpose::STANDARD
                        .encode(PublicKey::from(&ephemeral).as_bytes()),
                    nonce: base64::engine::general_purpose::STANDARD.encode(nonce),
                    ciphertext: String::new(),
                    service_public_key: signer.public_key().to_owned(),
                    signature: String::new(),
                };
            if action == crate::machine_protocol::ProviderAuthAction::Apply {
                let mut bundle = bundle.clone();
                bundle.values.insert(
                    "api_key".to_owned(),
                    base64::engine::general_purpose::STANDARD
                        .encode(format!("fixture-key-{auth_generation}")),
                );
                let pt = serde_json::to_vec(&bundle).unwrap();
                let ct = XChaCha20Poly1305::new(Key::from_slice(&key))
                    .encrypt(
                        XNonce::from_slice(&nonce),
                        Payload {
                            msg: &pt,
                            aad: &crate::machine_plugins::provider_auth_aad(&env),
                        },
                    )
                    .unwrap();
                env.ciphertext = base64::engine::general_purpose::STANDARD.encode(ct);
            }
            env.signature = signer
                .sign_namespaced(
                    crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                    &env.proof(),
                )
                .unwrap();
            env
        };
        store
            .apply_auth(&seal(crate::machine_protocol::ProviderAuthAction::Apply, 2))
            .await
            .unwrap();

        let old_launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-portable-carry".into(),
            provider: pkg_old.manifest.id.clone(),
            provider_version: "3.6.56".into(),
            provider_generation_digest: inv_old.generation_digest.clone(),
            provider_account_id: account.clone(),
            provider_auth_generation: Some(2),
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".into(),
            agent_session_id: Some("thread-1".into()),
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "gen-1".into(),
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
        };
        let old_launch_id = store.begin_bound_account_worker(&old_launch).unwrap();

        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: PathBuf::from("/tmp/unused.sock"),
            worker_command: PathBuf::from("/bin/false"),
            desired_generation: "gen-1".into(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: root.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let (controller_tx, mut controller_rx) = mpsc::unbounded_channel();
        broker.install_controller(controller_tx);
        let (worker_tx, _worker_rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "sess-portable-carry".into(),
                epoch: "epoch-old".into(),
                generation: "gen-1".into(),
                executable: Some("/bin/false".into()),
                fallback_for: None,
                connection_id: 1,
                tx: worker_tx,
            })
            .unwrap();
        broker
            .workers
            .lock()
            .get_mut("sess-portable-carry")
            .unwrap()
            .snapshot
            .launch = Some(old_launch.clone());
        broker
            .sessions
            .lock()
            .insert("sess-portable-carry".into(), old_launch.clone());
        while controller_rx.try_recv().is_ok() {}

        let mut new_launch = old_launch.clone();
        new_launch.provider_version = pkg_new.manifest.version.clone();
        new_launch.provider_generation_digest = inv_new.generation_digest.clone();
        new_launch.adopt_only = true;

        // Broker MUST accept the portable Service-vault cross-release adoption
        // (emits Frame::Snapshot, NOT "session subscription cannot change").
        handle_core_command(
            &broker,
            CoreCommand::EnsureSession {
                session: new_launch.clone(),
            },
        )
        .await;
        let frame = controller_rx.recv().await.expect("snapshot emitted");
        assert!(
            matches!(frame, Frame::Snapshot { .. }),
            "expected Snapshot acceptance for portable cross-release adoption, got {frame:?}"
        );
        let ack = controller_rx.recv().await.expect("ensure acceptance ack");
        assert!(
            matches!(
                ack,
                Frame::CommandAck {
                    ref command_id,
                    accepted: true,
                    reason: None,
                    ..
                } if command_id == "ensure:sess-portable-carry"
            ),
            "expected explicit ensure acceptance ACK, got {ack:?}"
        );
        // R3-H6: live sessions keeps the running worker's metadata; replacement
        // target is staged separately until its correlated reset stop executes.
        assert_eq!(
            broker
                .sessions
                .lock()
                .get("sess-portable-carry")
                .map(|s| s.provider_version.as_str()),
            Some("3.6.56")
        );
        assert_eq!(
            broker
                .staged_reset_declarations
                .lock()
                .get("sess-portable-carry")
                .map(|d| d.session.provider_version.as_str()),
            Some("3.6.58")
        );

        // After the old worker exits, spawn carry proof prepares AND commits cleanly.
        store
            .record_account_worker_exit_current("sess-portable-carry", &account, old_launch_id)
            .unwrap();
        let carry = store
            .prepare_contained_account_worker_carry(&new_launch)
            .unwrap()
            .expect("portable carry proof prepared");
        // TOCTOU: revoking the replica after prepare MUST cause begin to fail closed.
        store
            .apply_auth(&seal(crate::machine_protocol::ProviderAuthAction::Wipe, 3))
            .await
            .unwrap();
        assert!(
            store
                .begin_contained_account_worker_with_carry(&new_launch, None, Some(&carry))
                .is_err(),
            "revoking replica between prepare and begin must fail closed"
        );
        // Re-applying credentials allows fresh carry preparation and commit.
        store
            .apply_auth(&seal(crate::machine_protocol::ProviderAuthAction::Apply, 4))
            .await
            .unwrap();
        // Materialize generation 2 metadata so historical generation 2 stays valid under replica gen 4,
        // and project launch context for historical generation 2 (R3-H3).
        let mat_dir = store
            .for_account(&account)
            .unwrap()
            .auth_watch_root()
            .join(&pkg_old.manifest.id)
            .join("materialized/generations/2");
        std::fs::create_dir_all(&mat_dir).unwrap();
        std::fs::write(
            mat_dir.join("metadata.json"),
            serde_json::to_vec(&serde_json::json!({
                "auth_generation": 2,
                "auth_contract_fingerprint": crate::provider_account::portable_contract::fingerprint(&pkg_old).unwrap(),
                "projection_schema": pkg_old.manifest.authentication.projection_schema,
            }))
            .unwrap(),
        )
        .unwrap();
        let _ = store
            .for_account(&account)
            .unwrap()
            .launch_context(&pkg_new.manifest.id, &inv_new.generation_digest, Some(2))
            .unwrap();
        assert!(
            store
                .prepare_contained_account_worker_carry(&new_launch)
                .unwrap()
                .is_some(),
            "fresh portable carry proof prepared"
        );
        portable_launch::assert_rotation_retries(
            broker.args.clone(),
            &new_launch,
            root.path(),
            |generation| {
                seal(
                    crate::machine_protocol::ProviderAuthAction::Apply,
                    generation,
                )
            },
        )
        .await;
        // The existing cross-release readmission must remain valid after the
        // launch fixture has settled the fresh binding.
        assert!(store.account_worker_binding_matches(&new_launch).unwrap());
    }

    #[tokio::test]
    async fn rejected_adopt_only_ensure_fences_pipelined_reset_stop_without_stopping_worker() {
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let broker = Arc::new(broker);
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        while rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}

        let mut bad_declaration = launch.clone();
        bad_declaration.adopt_only = true;
        bad_declaration.provider_account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        handle_core_command(
            &broker,
            CoreCommand::EnsureSession {
                session: bad_declaration,
            },
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "ensure:sess-1" && reason.contains("subscription cannot change")
        ));

        // A pipelined reset stop immediately behind the rejected adopt-only
        // declaration MUST be rejected without stopping the healthy worker!
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-pipelined-1".into(),
            },
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "reset-pipelined-1"
                && reason.starts_with(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_PREFIX)
        ));
        assert!(
            !broker.reset_fenced_sessions.lock().contains_key("sess-1"),
            "R2-M5: rejected adopt-only declaration must NOT reuse reset_fenced_sessions"
        );
        assert!(
            worker_rx.try_recv().is_err(),
            "healthy running worker must NOT receive Stop after rejected adopt-only declaration"
        );
        assert!(broker.workers.lock().contains_key("sess-1"));

        // A subsequent valid declaration clears the fence cleanly.
        let mut valid_declaration = launch;
        valid_declaration.adopt_only = true;
        handle_core_command(
            &broker,
            CoreCommand::EnsureSession {
                session: valid_declaration,
            },
        )
        .await;
        assert!(matches!(rx.recv().await, Some(Frame::Snapshot { .. })));
        assert!(!broker.is_adopt_declaration_rejected("sess-1"));
    }

    #[tokio::test]
    async fn overflowed_adopt_only_ensure_fences_pipelined_reset_and_older_queued_ensure_cannot_clear_it()
     {
        // R2-H5 + R2-M4 + R2-M5: when the Machine core command queue is full
        // and rejects an adopt-only EnsureSession, overflow fencing runs
        // synchronously before the next frame; an earlier queued EnsureSession
        // cannot clear that fence, the pipelined reset stop is rejected with
        // RESET_REFUSED_BEFORE_EFFECT_REASON, and reset_fenced_sessions stays
        // untouched so unrelated rollouts proceed.
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        let lease = broker.install_controller(ctrl_tx);
        while ctrl_rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}

        // 1-slot channel: enqueue an earlier valid EnsureSession (seq=1) to
        // saturate the queue, then attempt an adopt-only EnsureSession (seq=2).
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1);
        let mut earlier = launch.clone();
        earlier.adopt_only = true;
        wrap_up::enqueue_leased_core_command(
            &broker,
            lease,
            &cmd_tx,
            CoreCommand::EnsureSession { session: earlier },
        )
        .unwrap();

        let mut overflowed = launch.clone();
        overflowed.adopt_only = true;
        overflowed.provider_version = "2.0.0".into();
        wrap_up::enqueue_leased_core_command(
            &broker,
            lease,
            &cmd_tx,
            CoreCommand::EnsureSession {
                session: overflowed,
            },
        )
        .unwrap();
        assert!(matches!(
            ctrl_rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                ..
            }) if command_id == "ensure:sess-1"
        ));
        assert!(broker.is_adopt_declaration_rejected("sess-1"));
        assert!(!broker.reset_fenced_sessions.lock().contains_key("sess-1"));

        // Drain and execute the earlier queued EnsureSession (seq=1): MUST NOT
        // clear the later overflow fence (seq=2)!
        let (earlier_lease, earlier_cmd, earlier_guard) = cmd_rx.recv().await.unwrap();
        let earlier_seq = earlier_guard.ensure_seq;
        drop(earlier_guard);
        COMMAND_LEASE
            .scope(
                earlier_lease,
                ENSURE_INGRESS_SEQ.scope(earlier_seq, handle_core_command(&broker, earlier_cmd)),
            )
            .await;
        assert!(
            broker.is_adopt_declaration_rejected("sess-1"),
            "earlier EnsureSession seq must not clear a later overflow fence"
        );
        while ctrl_rx.try_recv().is_ok() {}

        // Now a pipelined reset stop arrives after the queue opened up: MUST
        // be rejected with RESET_REFUSED_BEFORE_EFFECT_REASON without stopping
        // the incumbent worker.
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-after-overflow".into(),
            },
        )
        .await;
        assert!(matches!(
            ctrl_rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "reset-after-overflow"
                && reason == crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON
        ));
        assert!(worker_rx.try_recv().is_err());

        // A newer valid EnsureSession (seq=3 > seq=2) clears the fence.
        let mut newer = launch;
        newer.adopt_only = true;
        let newer_seq = Some(broker.next_ensure_seq());
        ENSURE_INGRESS_SEQ
            .scope(
                newer_seq,
                handle_core_command(&broker, CoreCommand::EnsureSession { session: newer }),
            )
            .await;
        assert!(!broker.is_adopt_declaration_rejected("sess-1"));
    }

    #[tokio::test]
    async fn adopt_only_replacement_stays_separate_from_live_sessions_and_default_snapshot() {
        // R3-H6: an adopt_only replacement declaration must NOT mutate live
        // `sessions`, must NOT trigger `maybe_cutover` on an idle draining
        // worker, and must NOT be overwritten by a live default-account worker
        // snapshot before its correlated `StopSession("reset-...")` consumes it.
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        *broker.desired_generation.lock() = "gen-next".into();
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let worker_conn = broker.workers.lock().get("sess-1").unwrap().connection_id;
        let worker_epoch = broker.workers.lock().get("sess-1").unwrap().epoch.clone();
        broker
            .workers
            .lock()
            .get_mut("sess-1")
            .unwrap()
            .snapshot
            .drain_requested = true;
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        broker.install_controller(ctrl_tx);
        while ctrl_rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}

        let mut target = launch.clone();
        target.provider_version = "2.0.0".into();
        target.provider_generation_digest = "sha256:target".into();
        target.adopt_only = true;
        handle_core_command(
            &broker,
            CoreCommand::EnsureSession {
                session: target.clone(),
            },
        )
        .await;

        assert!(matches!(ctrl_rx.recv().await, Some(Frame::Snapshot { .. })));
        assert!(matches!(
            ctrl_rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: true,
                reason: None,
                ..
            }) if command_id == "ensure:sess-1"
        ));
        // Live sessions still holds old launch, worker was NOT stopped by maybe_cutover!
        assert_eq!(
            broker
                .sessions
                .lock()
                .get("sess-1")
                .map(|s| s.provider_version.as_str()),
            Some(launch.provider_version.as_str())
        );
        assert!(
            worker_rx.try_recv().is_err(),
            "adopt_only replacement must not trigger maybe_cutover before reset stop"
        );
        assert!(broker.replacing.lock().is_empty());

        // A live default-account snapshot carrying old launch metadata updates
        // `sessions` only and MUST NOT overwrite `staged_reset_declarations`.
        let mut live_snap = broker
            .workers
            .lock()
            .get("sess-1")
            .unwrap()
            .snapshot
            .clone();
        live_snap.worker_epoch = worker_epoch;
        live_snap.launch = Some(launch.clone());
        assert!(broker.update_snapshot(live_snap, worker_conn));
        assert_eq!(
            broker
                .staged_reset_declarations
                .lock()
                .get("sess-1")
                .map(|d| d.session.provider_version.as_str()),
            Some("2.0.0")
        );

        // Correlated reset stop consumes the exact staged 2.0.0 target.
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-r3-h6".into(),
            },
        )
        .await;
        assert_eq!(
            broker
                .sessions
                .lock()
                .get("sess-1")
                .map(|s| s.provider_version.as_str()),
            Some("2.0.0")
        );
        assert!(broker.staged_reset_declarations.lock().is_empty());
    }

    #[tokio::test]
    async fn retried_reset_stop_replays_recorded_outcome_and_bounds_pre_effect_by_epoch() {
        // R3-H7: once a reset stop ID took effect, re-delivering the same stop
        // ID after reconnect (even if a subsequent adopt-only Ensure was
        // rejected!) MUST replay `accepted: true` without repeating the reset
        // or fabricating a pre-effect refusal. Conversely, a pre-effect refusal
        // replays its prefix only while the incumbent epoch is unchanged.
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        broker.install_controller(ctrl_tx);
        while ctrl_rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}

        let mut target = launch.clone();
        target.provider_version = "2.0.0".into();
        target.adopt_only = true;
        handle_core_command(&broker, CoreCommand::EnsureSession { session: target }).await;
        while ctrl_rx.try_recv().is_ok() {}

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-idempotent-1".into(),
            },
        )
        .await;
        assert!(matches!(
            ctrl_rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: true,
                reason: None,
                ..
            }) if command_id == "reset-idempotent-1"
        ));
        while worker_rx.try_recv().is_ok() {}

        // Even if an adopt-only rejection fence is now active on sess-1,
        // redelivering `reset-idempotent-1` MUST replay `accepted: true` and
        // MUST NOT emit RESET_REFUSED_BEFORE_EFFECT_REASON!
        broker.fence_rejected_adopt_declaration("sess-1", broker.next_ensure_seq());
        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-idempotent-1".into(),
            },
        )
        .await;
        assert!(matches!(
            ctrl_rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: true,
                reason: None,
                ..
            }) if command_id == "reset-idempotent-1"
        ));

        // Now test a pre-effect refusal bound to incumbent epoch:
        let (broker2, launch2, _) = reconnecting_worker_fixture();
        broker2
            .sessions
            .lock()
            .insert("sess-1".into(), launch2.clone());
        let broker2 = Arc::new(broker2);
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        broker2.install_controller(tx2);
        while rx2.try_recv().is_ok() {}
        broker2.fence_rejected_adopt_declaration("sess-1", broker2.next_ensure_seq());
        handle_core_command(
            &broker2,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-refused-1".into(),
            },
        )
        .await;
        assert!(matches!(
            rx2.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "reset-refused-1"
                && reason.starts_with(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_PREFIX)
        ));
        // Same epoch: replays pre-effect refusal.
        handle_core_command(
            &broker2,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-refused-1".into(),
            },
        )
        .await;
        assert!(matches!(
            rx2.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "reset-refused-1"
                && reason.starts_with(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_PREFIX)
        ));
        // Epoch changes: replay MUST strip pre-effect prefix.
        broker2.workers.lock().get_mut("sess-1").unwrap().epoch = "epoch-different".into();
        handle_core_command(
            &broker2,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-refused-1".into(),
            },
        )
        .await;
        assert!(matches!(
            rx2.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "reset-refused-1"
                && !reason.starts_with(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_PREFIX)
        ));
    }

    #[tokio::test]
    async fn release_tombstone_preserves_newer_overflow_fence() {
        // R3-M16: an older Hibernate or readmission calling release_tombstone
        // MUST NOT erase a newer adopt-only overflow/rejection fence.
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        broker
            .sessions
            .lock()
            .insert("sess-1".into(), launch.clone());
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        broker.install_controller(ctrl_tx);
        while ctrl_rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}

        let seq = broker.next_ensure_seq();
        broker.fence_rejected_adopt_declaration("sess-1", seq);
        broker.release_tombstone("sess-1");
        assert!(
            broker.is_adopt_declaration_rejected("sess-1"),
            "release_tombstone must preserve overflow/rejection fence"
        );

        handle_core_command(
            &broker,
            CoreCommand::StopSession {
                session_id: "sess-1".into(),
                command_id: "reset-after-tombstone-release".into(),
            },
        )
        .await;
        assert!(matches!(
            ctrl_rx.recv().await,
            Some(Frame::CommandAck {
                command_id,
                accepted: false,
                reason: Some(reason),
                ..
            }) if command_id == "reset-after-tombstone-release"
                && reason == crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON
        ));
        assert!(worker_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn clean_exited_worker_disconnect_preserves_exited_state_and_detail_across_inventory() {
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        broker.attach_controller_with_outer(
            crate::runtime_wire::PROTOCOL_VERSION,
            Some(crate::runtime_wire::PROTOCOL_VERSION),
            &ctrl_tx,
            None,
        );
        let _ = ctrl_rx.try_recv(); // Welcome

        // Worker publishes clean recycle WorkerState::Exited before closing its socket.
        let _ = broker.update_from_event(
            &launch.session_id,
            1,
            10,
            &RuntimeEvent::Status {
                state: WorkerState::Exited,
                detail: Some("provider_worker_recycled".to_owned()),
            },
        );
        let peer = broker
            .remove_worker(&launch.session_id, 1)
            .expect("registered peer");
        broker
            .worker_disconnected(launch.session_id.clone(), peer, None)
            .await;

        let disconnect_snap = match ctrl_rx.try_recv().expect("disconnect snapshot") {
            Frame::Snapshot { worker } => worker,
            other => panic!("expected Frame::Snapshot, got {other:?}"),
        };
        assert_eq!(disconnect_snap.state, WorkerState::Exited);
        assert_eq!(
            disconnect_snap.exit_detail.as_deref(),
            Some("provider_worker_recycled")
        );

        // Inventory / reconnect Welcome must keep WorkerState::Exited and its exit detail.
        let snaps = broker.snapshots();
        let dormant = snaps
            .iter()
            .find(|s| s.session_id == launch.session_id)
            .expect("dormant snapshot");
        assert_eq!(dormant.state, WorkerState::Exited);
        assert_eq!(
            dormant.exit_detail.as_deref(),
            Some("provider_worker_recycled")
        );
        assert!(!dormant.has_connected_owner());
    }

    #[test]
    fn broker_inventory_combines_worker_and_broker_pending_prompt_counts() {
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let mut snap = broker.snapshots().into_iter().next().expect("worker");
        snap.state = WorkerState::Running;
        snap.pending_prompt_count = 1;
        assert!(broker.update_snapshot(snap, 1));
        broker.queue_pending(
            &launch.session_id,
            WorkerCommand::Prompt {
                command_id: "queued-1".into(),
                turn_id: "t-q1".into(),
                content: vec![serde_json::json!({"type": "text", "text": "queued"})],
                cmid: None,
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        let combined = broker.snapshots().into_iter().next().expect("worker");
        assert_eq!(combined.pending_prompt_count, 2);

        // Replaying an already-snapshotted TurnStarted (seq <= watermark 10) must NOT subtract.
        let _ = broker.update_from_event(
            &launch.session_id,
            1,
            10,
            &RuntimeEvent::TurnStarted {
                turn_id: "t-old".into(),
                command_id: "old-1".into(),
            },
        );
        let after_replay = broker.snapshots().into_iter().next().expect("worker");
        assert_eq!(after_replay.pending_prompt_count, 2);

        // Fresh TurnStarted (seq > watermark 10) decrements worker's own count once,
        // leaving broker's 1 queued prompt; replaying seq 11 again is idempotent (R5-M8).
        let _ = broker.update_from_event(
            &launch.session_id,
            1,
            11,
            &RuntimeEvent::TurnStarted {
                turn_id: "t-live".into(),
                command_id: "live-1".into(),
            },
        );
        let _ = broker.update_from_event(
            &launch.session_id,
            1,
            11,
            &RuntimeEvent::TurnStarted {
                turn_id: "t-live".into(),
                command_id: "live-1".into(),
            },
        );
        let after_start = broker.snapshots().into_iter().next().expect("worker");
        assert_eq!(after_start.pending_prompt_count, 1);
    }

    #[tokio::test]
    async fn rollout_cutover_waits_for_launch_readiness() {
        let (broker, launch, mut rx) = reconnecting_worker_fixture();
        let id = &launch.session_id;
        *broker.desired_generation.lock() = launch.generation.clone();
        broker.launching.lock().insert(id.clone());
        let mut snapshot = broker.snapshots().pop().unwrap();
        snapshot.state = WorkerState::Starting;
        snapshot.current_turn_id = None;
        snapshot.pending_prompt_count = 0;
        assert!(broker.update_snapshot(snapshot, 1));

        broker.roll_provider(&launch.provider, None, false);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Frame::WorkerCommand {
                command: WorkerCommand::Drain,
                ..
            }
        ));
        for state in [WorkerState::Running, WorkerState::Draining] {
            let mut snapshot = broker.snapshots().pop().unwrap();
            snapshot.state = state;
            assert!(broker.update_snapshot(snapshot, 1));
            broker.maybe_cutover(id);
            assert!(!broker.replacing.lock().contains_key(id));
            assert!(rx.try_recv().is_err());
        }

        let (_exit_tx, exit_rx) = oneshot::channel();
        broker.wait_worker_ready(&launch, exit_rx).await.unwrap();
        broker.finish_launch(id, true);
        assert!(broker.replacing.lock().contains_key(id));
        assert!(matches!(
            rx.try_recv().unwrap(),
            Frame::WorkerCommand {
                command: WorkerCommand::Stop { .. },
                ..
            }
        ));
    }

    #[test]
    fn rollout_cutover_preserves_preconnect_provider_roll() {
        let (broker, launch, _) = reconnecting_worker_fixture();
        let id = &launch.session_id;
        broker.workers.lock().remove(id);
        *broker.desired_generation.lock() = launch.generation.clone();
        broker.launching.lock().insert(id.clone());
        broker.roll_provider(&launch.provider, None, false);
        let (tx, _rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: id.clone(),
                epoch: "replacement".into(),
                generation: launch.generation.clone(),
                executable: None,
                fallback_for: None,
                connection_id: 2,
                tx,
            })
            .unwrap();
        assert!(broker.snapshots().pop().unwrap().drain_requested);
        broker.finish_launch(id, false);
        assert!(!broker.preconnect_rolls.lock().contains(id));
    }

    #[test]
    fn r5_h4_rollout_cutover_waits_for_in_transit_prompt_evidence() {
        let (broker, launch, mut worker_rx) = reconnecting_worker_fixture();
        *broker.desired_generation.lock() = "gen-2".to_owned();
        let mut idle = broker.snapshots().into_iter().next().expect("worker");
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;
        idle.pending_prompt_count = 0;
        assert!(broker.update_snapshot(idle, 1));
        broker.mark_worker_welcomed(&launch.session_id, 1);

        // Hand prompt directly to worker channel (now absent from broker queue & worker snapshot).
        broker.route_prompt_guarded(
            &launch.session_id,
            WorkerCommand::Prompt {
                command_id: "cmd-in-transit".into(),
                turn_id: "turn-in-transit".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                cmid: None,
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert!(matches!(
            worker_rx.try_recv().expect("prompt routed to worker"),
            Frame::WorkerCommand {
                command: WorkerCommand::Prompt { ref command_id, .. },
                ..
            } if command_id == "cmd-in-transit"
        ));

        // Rollout requests drain while prompt is still in transit (no Snapshot or Ack yet).
        broker
            .workers
            .lock()
            .get_mut(&launch.session_id)
            .expect("worker")
            .snapshot
            .drain_requested = true;
        assert_eq!(
            broker
                .snapshots()
                .into_iter()
                .next()
                .expect("worker")
                .pending_prompt_count,
            1,
            "R5-H4: snapshots must count unresolved in-transit prompt handoffs"
        );
        assert!(
            broker
                .try_admit_rollout_cutover(&launch.session_id)
                .is_none(),
            "R5-H4: rollout must not enqueue Stop while a prompt handoff is unresolved"
        );
        assert!(worker_rx.try_recv().is_err());

        // Correlated worker refusal settles the handoff and immediately admits rollout cutover.
        broker.handle_worker_command_ack(
            "epoch-1",
            1,
            Frame::CommandAck {
                busy: None,
                session_id: launch.session_id.clone(),
                command_id: "cmd-in-transit".into(),
                accepted: false,
                reason: Some("rejected".into()),
            },
        );
        assert!(matches!(
            worker_rx
                .try_recv()
                .expect("rollout Stop after correlated ack"),
            Frame::WorkerCommand {
                command: WorkerCommand::Stop { .. },
                ..
            }
        ));
    }

    #[tokio::test]
    async fn r5_m9_terminal_snapshot_and_same_epoch_reconnect_preserve_clean_recycle_detail() {
        let (broker, launch, _worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        broker.attach_controller_with_outer(
            crate::runtime_wire::PROTOCOL_VERSION,
            Some(crate::runtime_wire::PROTOCOL_VERSION),
            &ctrl_tx,
            None,
        );
        let _ = ctrl_rx.try_recv(); // Welcome

        // Worker streams validated clean-recycle Exited status at seq 10.
        let _ = broker.update_from_event(
            &launch.session_id,
            1,
            10,
            &RuntimeEvent::Status {
                state: WorkerState::Exited,
                detail: Some("provider_worker_recycled".to_owned()),
            },
        );
        // Subsequent snapshot at seq 10 (e.g. accepted-prompt snapshot) clears wire exit_detail
        // and even carries stale non-terminal state; broker must preserve validated detail.
        let mut trailing_snap = broker.snapshots().into_iter().next().expect("worker");
        trailing_snap.last_runtime_seq = 10;
        trailing_snap.state = WorkerState::Running;
        trailing_snap.exit_detail = None;
        assert!(broker.update_snapshot(trailing_snap.clone(), 1));

        // Same-epoch worker reconnect + fresh snapshot with exit_detail=None must ALSO preserve it.
        let (tx2, _rx2) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: launch.session_id.clone(),
                epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/bin/false".to_owned()),
                fallback_for: None,
                connection_id: 2,
                tx: tx2,
            })
            .expect("same-epoch reconnect");
        trailing_snap.state = WorkerState::Exited;
        trailing_snap.exit_detail = None;
        assert!(broker.update_snapshot(trailing_snap, 2));

        let peer = broker
            .remove_worker(&launch.session_id, 2)
            .expect("reconnected peer");
        broker
            .worker_disconnected(launch.session_id.clone(), peer, None)
            .await;

        let disconnect_snap = match ctrl_rx.try_recv().expect("disconnect snapshot") {
            Frame::Snapshot { worker } => worker,
            other => panic!("expected Frame::Snapshot, got {other:?}"),
        };
        assert_eq!(disconnect_snap.state, WorkerState::Exited);
        assert_eq!(
            disconnect_snap.exit_detail.as_deref(),
            Some("provider_worker_recycled")
        );
        let dormant = broker
            .snapshots()
            .into_iter()
            .find(|s| s.session_id == launch.session_id)
            .expect("dormant snapshot");
        assert_eq!(dormant.state, WorkerState::Exited);
        assert_eq!(
            dormant.exit_detail.as_deref(),
            Some("provider_worker_recycled")
        );
    }
}
