//! Cowboy-side client for the stable Machine runtime broker.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

pub mod btw;
mod custody;
pub mod handoff;
mod inventory;
mod snapshot;
use declarations::{resend_declaration, snapshot_satisfies_ensure, update_declaration};
use inventory::{merge_worker_snapshots_with_protocol, update_worker_snapshots};
pub use reset_lifecycle::ReloadFenceGuard;
use reset_lifecycle::{begin_reset, reset_after_workspace_replacement};
#[cfg(test)]
use snapshot::apply_snapshot;
pub use snapshot::{CrashedWorkerObservation, CrashedWorkerSighting};
use snapshot::{project_snapshot, queue_permission};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{mpsc, oneshot};

use crate::core::{Event, Hub, Status, config_option_accepts, wait_reason};

pub mod account_gate;
pub mod account_stop;
mod broker_protocol;
mod config_sync;
#[cfg(test)]
mod context_fence_tests;
mod declarations;
mod deferred_notice_receipts;
#[cfg(test)]
mod late_echo_tests;
#[cfg(test)]
mod moved_output_tests;
#[cfg(test)]
mod restart_replay_tests;
pub use deferred_notice_receipts::reconcile_deferred_undelivered_notices_for_machine;
mod cache_events;
mod departing_cleanup;
mod hibernation;
mod highwaters;
mod interrupted_reload;
mod subagent_delivery;
#[cfg(test)]
mod undelivered_replay_tests;
mod worker_end;
mod worker_tasks;
pub use highwaters::RuntimeHighwaters;
#[cfg(test)]
use highwaters::update_snapshot_from_event;
mod native_admission;
mod native_donor;
mod notice_recovery;
mod paused_output;
mod pending_commands;
mod prompt_tracking;
mod protocol_gate;
pub mod pump_observation;
mod refused_start;
mod repeats;
mod reset_admission;
#[cfg(test)]
pub(crate) use reset_admission::tests::named_reload_fixture;
mod reset_lifecycle;
mod startup_watch;
pub mod turn_end;
mod wakeups;
mod worker_authority;
mod wrap_up;
use crate::runtime_wire::{
    CoreCommand, Frame, FrameReader, PROTOCOL_VERSION, PeerRole, RuntimeEvent, StartSession,
    WorkerSnapshot, WorkerState, read_frame, write_frame,
};
use broker_protocol::{BROKER_PROTOCOL_FLOOR, validate_protocol};
#[cfg(test)]
use config_sync::queue_persisted_config;
use config_sync::{
    discard_pending_config, fail_config_startup, queue_config_value,
    queue_persisted_config_for_session, sync_config_for_worker, take_pending_prompts,
    take_unattempted_pending_prompts,
};
use pending_commands::PendingCommands;
#[cfg(test)]
use protocol_gate::command_supported;
use protocol_gate::{
    adapt_command_for_peer, command_unsupported_reason, subagent_cancel_supported,
};
#[cfg(test)]
use wrap_up::merge_worker_snapshots;

const BROKER_RECONNECT_INITIAL_DELAY: Duration = Duration::from_millis(100);
const BROKER_RECONNECT_MAX_DELAY: Duration = Duration::from_secs(5);
const BROKER_CONNECTION_STABLE_AFTER: Duration = Duration::from_secs(10);
const BROKER_FRAME_SEND_TIMEOUT: Duration = Duration::from_secs(15);

async fn write_broker_frame<W: tokio::io::AsyncWrite + Unpin + Send>(
    writer: &mut W,
    frame: &Frame,
) -> Result<()> {
    tokio::time::timeout(BROKER_FRAME_SEND_TIMEOUT, write_frame(writer, frame))
        .await
        .context("Machine broker frame write timed out")??;
    Ok(())
}

fn broker_retry_delay(backoff: &mut Duration, stable_connection: bool) -> Duration {
    if stable_connection {
        *backoff = BROKER_RECONNECT_INITIAL_DELAY;
    }
    let delay = *backoff;
    *backoff = (*backoff * 2).min(BROKER_RECONNECT_MAX_DELAY);
    delay
}

pub struct RemoteBootstrap {
    #[cfg_attr(
        not(any(test, feature = "test-support")),
        expect(dead_code, reason = "copied into Shared by the test constructor")
    )]
    socket: PathBuf,
    reader: FrameReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    workers: Vec<WorkerSnapshot>,
    buffered: Vec<Frame>,
    protocol: u16,
}

impl RemoteBootstrap {
    /// Acquire the Machine broker controller lease through an authenticated
    /// transport, such as a Machine WebSocket tunnel.
    pub async fn from_stream(socket: PathBuf, stream: UnixStream) -> Result<Self> {
        let (reader, writer, workers, buffered, protocol) = connect_settled_stream(stream).await?;
        Ok(Self {
            socket,
            reader,
            writer,
            workers,
            buffered,
            protocol,
        })
    }
}

pub struct Shared {
    btw: btw::Channel,
    handoff: handoff::Channel,
    socket: PathBuf,
    /// The authenticated Machine behind this connection. Sessions route to a
    /// runtime only through `meta.machine_id`, so no frame from it may speak
    /// for another Machine's session. `None` only in test harnesses.
    machine_id: Option<String>,
    hub: Hub,
    inventory_seen: AtomicBool,
    pending_inventory: Mutex<HashMap<String, (WorkerSnapshot, u16, bool)>>,
    pending_tail_reads: Mutex<HashSet<String>>,
    pending_worker_events: Mutex<HashMap<String, VecDeque<(Frame, usize)>>>,
    /// Sessions of which this connection dropped events without an ACK, because
    /// their history cannot be read.
    withheld_events: Mutex<HashSet<String>>,
    /// Sessions whose worker still has a conversation that was cleared.
    cleared_workers: Mutex<HashSet<String>>,
    /// Workers of moved sessions, and up to where this connection has
    /// acknowledged their events.
    stored_acks: Mutex<HashMap<(String, String), u64>>,
    pending: Mutex<PendingCommands>,
    steering: Mutex<HashMap<(String, String), oneshot::Sender<String>>>,
    /// The Machine starts a `native_fork` launch with `session/fork`; an
    /// older one would ignore the field and open an empty thread.
    native_fork_protocol: bool,
    /// The negotiated Machine protocol. A Machine before
    /// `SUBAGENT_CANCEL_PROTOCOL_VERSION` would reject a `CancelSubagent`
    /// frame and drop the whole connection.
    machine_protocol: u16,
    account_admission: Mutex<crate::machine_protocol::account_admission::Capabilities>,
    hibernation_epoch_supported: AtomicBool,
    connection: Mutex<Option<crate::machine_control::ConnectionToken>>,
    account_stops: Mutex<HashMap<String, account_stop::Waiter>>,
    account_stop_keys: Mutex<HashMap<String, crate::session_agent_key::SessionAgentKey>>,
    sent: Mutex<HashSet<String>>,
    /// Commands whose transport handoff has been attempted (`native_admission::send`).
    /// Never cleared on reconnect — only on `CommandAck` or command removal — so
    /// runtime teardown can prove which queued notices never left the Controller.
    attempted_sends: Mutex<HashSet<String>>,
    /// Commands written to the transport more than once (retries after lost ACK).
    retransmitted_sends: Mutex<HashSet<String>>,
    /// Uncertain pre-recovery commands fenced from replay after a failed
    /// execution recovery (skipped by `send_pending` even across reconnects).
    fenced_commands: Mutex<HashSet<String>>,
    in_flight_prompts: Mutex<prompt_tracking::InFlightPrompts>,
    /// Launch metadata re-declared after every broker reconnect. These are
    /// registry claims, not pending commands: absence never authorizes Machine broker
    /// to spawn while surviving workers are still converging.
    declarations: Mutex<HashMap<String, StartSession>>,
    /// Sessions whose last stop the Machine refused: a missing worker proves no end.
    refused_stops: Mutex<HashSet<String>>,
    /// The worker epoch each session's declaration repair was last sent for:
    /// a Machine acknowledges with the worker's own report, which still lacks
    /// the switches, so a repair goes once per worker.
    declaration_repairs: Mutex<HashMap<String, String>>,
    workers: Mutex<HashMap<String, WorkerSnapshot>>,
    crashed_worker_sightings: Mutex<HashMap<String, snapshot::SightingActivity>>,
    /// Verified draining crashed epochs (for cleanup-only execution requests
    /// and duplicate drain suppression).
    draining_crashed_epochs: Mutex<HashMap<String, snapshot::DrainingCrashedEpoch>>,
    departing_cleanup_epochs: Mutex<HashMap<String, Vec<snapshot::DepartingCleanupEpoch>>>,
    retired_crashed_epochs: Mutex<HashMap<(String, String), std::time::Instant>>,
    /// Worker epochs whose initial config snapshot has already triggered
    /// preference reconciliation. This prevents an agent that rejects a value
    /// from causing a config-option event/retry loop.
    config_sync_epochs: Mutex<HashMap<String, String>>,
    /// Keep prompts controller-owned until a replacement advertises the new
    /// release's supported configuration, including an authoritative empty list.
    config_startups: Mutex<HashSet<String>>,
    /// Sessions being atomically recycled. Old-worker events and snapshots are
    /// acknowledged but ignored until the reset-flavoured stop is accepted, so
    /// a late `Running` edge cannot drain a force-pushed prompt into the worker
    /// that is being fenced.
    resetting: Mutex<HashSet<String>>,
    /// Exact `reset-*` `StopSession` or `RecoverExecutionSession` command ID
    /// (or `parking:*` placeholder) owning the active reset for each session,
    /// so a stale superseded ACK cannot dismantle a newer reset.
    active_reset_commands: Mutex<HashMap<String, String>>,
    /// Exact `PendingCommands` version of `ensure:<sid>` paired with the active
    /// `reset-*` stop so `send_pending` never sends a reset stop without its
    /// declaration on the current connection (R2-H6).
    active_reset_ensure_versions: Mutex<HashMap<String, u64>>,
    /// Latest `EnsureSession` version written on the current broker connection
    /// (cleared beside `sent` on reconnect; R2-H6).
    sent_ensure_versions: Mutex<HashMap<String, u64>>,
    /// Exact `EnsureSession` version explicitly accepted by Machine
    /// (`CommandAck { command_id: "ensure:<sid>", accepted: true }`) on the
    /// current broker connection so `reset-` stops never pipeline into an
    /// older unfenced broker (R3-M15, R3-M17).
    accepted_reset_ensure_versions: Mutex<HashMap<String, u64>>,
    /// Monotonic version counter for reset & cancellation ownership (R2-M2).
    reset_generation: AtomicU64,
    /// Current versioned reset/cancellation owner per session (R2-M2).
    active_reset_owners: Mutex<HashMap<String, u64>>,
    /// Bounded set of `(session_id, worker_epoch)` observed terminal/ownerless
    /// while a reset is active so cancellation never treats an exited worker as
    /// a live survivor (R2-M3).
    reset_terminated_epochs: Mutex<HashSet<(String, String)>>,
    /// The epoch each reset replaces, and the replacement's own snapshot when
    /// it reached this Controller before the reset acknowledgement. Snapshots
    /// are ignored while resetting and the acknowledgement forgets the old
    /// worker, so without it the replacement's execution calls are refused as
    /// ownerless until some later snapshot arrives.
    reset_replacements: Mutex<HashMap<String, (String, Option<WorkerSnapshot>)>>,
    /// Dormant sessions projected as `Starting` when the client opened them,
    /// before the Machine reported its launch. A rejected declaration
    /// restores `Exited`; any worker snapshot replaces the projection.
    optimistic_revivals: Mutex<HashSet<String>>,
    /// Workers the Machine reported on another release than their session's.
    other_releases: refused_start::OtherReleases,
    highwaters: Mutex<Arc<RuntimeHighwaters>>,
    /// Per-connection earliest unresolved `runtime_seq` per `(session_id, worker_epoch)`.
    /// Withholds cumulative `Frame::Ack` and out-of-order projection past any
    /// sequence whose admission or call-notice settlement was retryable/unresolved.
    unresolved_highwater_floors: Mutex<HashMap<(String, String), u64>>,
    snapshot_admission: native_admission::SnapshotAdmission,
    interrupted_reloads: interrupted_reload::Interrupted,
    notify: mpsc::UnboundedSender<()>,
    pump_observation: pump_observation::PumpObservation,
    command_counter: AtomicU64,
    turn_counter: AtomicU64,
    connected: AtomicBool,
    account_stop_epoch: AtomicU64,
    protocol: AtomicU16,
    shutdown: AtomicBool,
    desired_generation: String,
    desired_worker_command: Option<String>,
    provider_auth: Option<Arc<crate::provider_service::ProviderAuthService>>,
    auth_recipient_key: Option<String>,
    telemetry: Mutex<Option<(String, crate::observability::Observability)>>,
    adoption_catalog: std::sync::OnceLock<Arc<crate::provider_catalog::ProviderCatalog>>,
    native_store: Mutex<Option<(String, crate::store::Store)>>,
    turn_ends: Mutex<Option<turn_end::Listener>>,
    account_gate: account_gate::AccountGate,
    /// Dedicated execution-recovery send fences (Finding 3 & Finding 8).
    /// Lock order across `Shared`:
    /// `projection_fence` -> `config_startups` -> `recovery_fences` -> `pending` -> `sent` -> `attempted_sends` -> `fenced_commands`.
    recovery_fences: Mutex<HashMap<String, notice_recovery::RecoveryFence>>,
    recovery_fence_counter: AtomicU64,
    /// Fenced `true` by `disconnect()` so a superseded runtime's bootstrap or
    /// event task cannot project snapshots into a replacement's `Hub` (Finding 13).
    projection_fence: Mutex<bool>,
    /// Optional wakeup hook fired after runtime-teardown notice retention so a
    /// dormant (`Exited`) parent wakes if a replacement runtime already connected (Finding 11).
    teardown_notice_wake: Mutex<Option<TeardownNoticeWake>>,
    wrap_up: wrap_up::WrapUpState,
}

/// Callback invoked after runtime-teardown notice retention to wake a dormant parent.
pub type TeardownNoticeWake = Arc<dyn Fn(&str, &str) + Send + Sync>;

pub struct RemoteRuntime {
    shared: Arc<Shared>,
    notify_rx: Mutex<Option<mpsc::UnboundedReceiver<()>>>,
}

pub struct SteeringDelivery {
    shared: Arc<Shared>,
    key: (String, String),
    command_id: String,
    receiver: Option<oneshot::Receiver<String>>,
}

impl SteeringDelivery {
    pub async fn outcome(mut self) -> String {
        tokio::time::timeout(
            Duration::from_secs(30),
            self.receiver.take().expect("one receiver"),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| "unknown".into())
    }
}

impl Drop for SteeringDelivery {
    fn drop(&mut self) {
        self.shared.steering.lock().remove(&self.key);
        self.shared.pending.lock().remove(&self.command_id);
        self.shared.sent.lock().remove(&self.command_id);
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RemoteRuntimeStats {
    pub workers: usize,
    pub busy_workers: usize,
    pub draining_workers: usize,
    /// Non-busy generation handoffs that still depend on broker-local
    /// readiness/fallback state. Machine broker updates wait for this to reach zero.
    pub handoff_workers: usize,
    pub pending_commands: usize,
}

impl RemoteRuntime {
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn new(
        hub: Hub,
        bootstrap: &RemoteBootstrap,
        desired_generation: String,
        desired_worker_command: Option<String>,
    ) -> Arc<Self> {
        Self::new_inner(
            hub,
            bootstrap,
            desired_generation,
            desired_worker_command,
            None,
        )
    }

    /// Accept Hub commands while the Machine broker handshake is still
    /// catching up. Controller restart otherwise has a multi-second window
    /// where the Machine WebSocket is authenticated but `RuntimeRouter` is
    /// empty, so a user send fails with "hawk is not connected".
    pub fn connecting(
        hub: Hub,
        machine_id: String,
        socket: PathBuf,
        desired_generation: String,
        provider_auth: Arc<crate::provider_service::ProviderAuthService>,
        machine_protocol: u16,
        auth_recipient_key: Option<String>,
    ) -> Arc<Self> {
        let (notify, notify_rx) = mpsc::unbounded_channel();
        Arc::new(Self {
            shared: Arc::new(Shared {
                socket,
                machine_id: Some(machine_id),
                hub,
                inventory_seen: AtomicBool::new(false),
                pending_inventory: Mutex::new(HashMap::new()),
                pending_tail_reads: Mutex::new(HashSet::new()),
                pending_worker_events: Mutex::new(HashMap::new()),
                refused_stops: Mutex::new(HashSet::new()),
                withheld_events: Mutex::new(HashSet::new()),
                cleared_workers: Mutex::default(),
                stored_acks: Mutex::default(),
                pending: Mutex::new(PendingCommands::default()),
                steering: Mutex::new(HashMap::new()),
                native_fork_protocol: machine_protocol
                    >= crate::machine_protocol::NATIVE_FORK_PROTOCOL_VERSION,
                machine_protocol,
                account_admission: Mutex::default(),
                hibernation_epoch_supported: AtomicBool::new(false),
                connection: Mutex::new(None),
                account_stops: Mutex::new(HashMap::new()),
                account_stop_keys: Mutex::new(HashMap::new()),
                sent: Mutex::new(HashSet::new()),
                attempted_sends: Mutex::new(HashSet::new()),
                retransmitted_sends: Mutex::new(HashSet::new()),
                fenced_commands: Mutex::new(HashSet::new()),
                in_flight_prompts: Mutex::new(prompt_tracking::InFlightPrompts::default()),
                declarations: Mutex::new(HashMap::new()),
                declaration_repairs: Mutex::new(HashMap::new()),
                workers: Mutex::new(HashMap::new()),
                crashed_worker_sightings: Mutex::new(HashMap::new()),
                draining_crashed_epochs: Mutex::new(HashMap::new()),
                departing_cleanup_epochs: Mutex::new(HashMap::new()),
                retired_crashed_epochs: Mutex::new(HashMap::new()),
                config_sync_epochs: Mutex::new(HashMap::new()),
                config_startups: Mutex::new(HashSet::new()),
                resetting: Mutex::new(HashSet::new()),
                active_reset_commands: Mutex::new(HashMap::new()),
                active_reset_ensure_versions: Mutex::new(HashMap::new()),
                sent_ensure_versions: Mutex::new(HashMap::new()),
                accepted_reset_ensure_versions: Mutex::new(HashMap::new()),
                reset_generation: AtomicU64::new(0),
                active_reset_owners: Mutex::new(HashMap::new()),
                reset_terminated_epochs: Mutex::new(HashSet::new()),
                reset_replacements: Mutex::new(HashMap::new()),
                optimistic_revivals: Mutex::new(HashSet::new()),
                other_releases: refused_start::OtherReleases::default(),
                highwaters: Mutex::new(Arc::new(RuntimeHighwaters::new())),
                unresolved_highwater_floors: Mutex::new(HashMap::new()),
                snapshot_admission: native_admission::SnapshotAdmission::default(),
                interrupted_reloads: interrupted_reload::Interrupted::default(),
                notify,
                pump_observation: pump_observation::PumpObservation::default(),
                command_counter: AtomicU64::new(seed_counter()),
                turn_counter: AtomicU64::new(seed_counter()),
                connected: AtomicBool::new(false),
                account_stop_epoch: AtomicU64::new(0),
                protocol: AtomicU16::new(0),
                shutdown: AtomicBool::new(false),
                desired_generation,
                desired_worker_command: None,
                provider_auth: Some(provider_auth),
                auth_recipient_key,
                telemetry: Mutex::new(None),
                adoption_catalog: std::sync::OnceLock::new(),
                native_store: Mutex::new(None),
                turn_ends: Mutex::new(None),
                account_gate: account_gate::AccountGate::default(),
                recovery_fences: Mutex::new(HashMap::new()),
                recovery_fence_counter: AtomicU64::new(0),
                projection_fence: Mutex::new(false),
                teardown_notice_wake: Mutex::new(None),
                btw: btw::Channel::default(),
                handoff: handoff::Channel::default(),
                wrap_up: wrap_up::WrapUpState::default(),
            }),
            notify_rx: Mutex::new(Some(notify_rx)),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    fn adopted(worker: &WorkerSnapshot) -> Option<(String, StartSession)> {
        let mut session = worker.launch.clone()?;
        session.adopt_only = true;
        session.initial_config_preferences = None;
        Some((session.session_id.clone(), session))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn new_inner(
        hub: Hub,
        bootstrap: &RemoteBootstrap,
        desired_generation: String,
        desired_worker_command: Option<String>,
        provider_auth: Option<Arc<crate::provider_service::ProviderAuthService>>,
    ) -> Arc<Self> {
        let (notify, notify_rx) = mpsc::unbounded_channel();
        let workers = &bootstrap.workers;
        let declarations = workers.iter().filter_map(Self::adopted).collect();
        Arc::new(Self {
            shared: Arc::new(Shared {
                socket: bootstrap.socket.clone(),
                machine_id: None,
                hub,
                inventory_seen: AtomicBool::new(false),
                pending_inventory: Mutex::new(HashMap::new()),
                pending_tail_reads: Mutex::new(HashSet::new()),
                pending_worker_events: Mutex::new(HashMap::new()),
                refused_stops: Mutex::new(HashSet::new()),
                withheld_events: Mutex::new(HashSet::new()),
                cleared_workers: Mutex::default(),
                stored_acks: Mutex::default(),
                pending: Mutex::new(PendingCommands::default()),
                steering: Mutex::new(HashMap::new()),
                native_fork_protocol: true,
                machine_protocol: crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                account_admission: Mutex::default(),
                hibernation_epoch_supported: AtomicBool::new(false),
                connection: Mutex::new(None),
                account_stops: Mutex::new(HashMap::new()),
                account_stop_keys: Mutex::new(HashMap::new()),
                sent: Mutex::new(HashSet::new()),
                attempted_sends: Mutex::new(HashSet::new()),
                retransmitted_sends: Mutex::new(HashSet::new()),
                fenced_commands: Mutex::new(HashSet::new()),
                in_flight_prompts: Mutex::new(prompt_tracking::InFlightPrompts::default()),
                declarations: Mutex::new(declarations),
                declaration_repairs: Mutex::new(HashMap::new()),
                workers: Mutex::new(
                    workers
                        .iter()
                        .cloned()
                        .map(|worker| (worker.session_id.clone(), worker))
                        .collect(),
                ),
                crashed_worker_sightings: Mutex::new(snapshot::seed_crashed_sightings(workers)),
                draining_crashed_epochs: Mutex::new(snapshot::seed_draining_crashed_epochs(
                    workers,
                )),
                departing_cleanup_epochs: Mutex::new(snapshot::seed_departing_cleanup_epochs(
                    workers,
                )),
                retired_crashed_epochs: Mutex::new(HashMap::new()),
                config_sync_epochs: Mutex::new(HashMap::new()),
                config_startups: Mutex::new(
                    workers
                        .iter()
                        .filter(|worker| worker.state == WorkerState::Starting)
                        .map(|worker| worker.session_id.clone())
                        .collect(),
                ),
                resetting: Mutex::new(HashSet::new()),
                active_reset_commands: Mutex::new(HashMap::new()),
                active_reset_ensure_versions: Mutex::new(HashMap::new()),
                sent_ensure_versions: Mutex::new(HashMap::new()),
                accepted_reset_ensure_versions: Mutex::new(HashMap::new()),
                reset_generation: AtomicU64::new(0),
                active_reset_owners: Mutex::new(HashMap::new()),
                reset_terminated_epochs: Mutex::new(HashSet::new()),
                reset_replacements: Mutex::new(HashMap::new()),
                optimistic_revivals: Mutex::new(HashSet::new()),
                other_releases: refused_start::OtherReleases::default(),
                highwaters: Mutex::new(Arc::new(RuntimeHighwaters::new())),
                unresolved_highwater_floors: Mutex::new(HashMap::new()),
                snapshot_admission: native_admission::SnapshotAdmission::default(),
                interrupted_reloads: interrupted_reload::Interrupted::default(),
                notify,
                pump_observation: pump_observation::PumpObservation::default(),
                command_counter: AtomicU64::new(seed_counter()),
                turn_counter: AtomicU64::new(seed_counter()),
                connected: AtomicBool::new(false),
                account_stop_epoch: AtomicU64::new(0),
                protocol: AtomicU16::new(bootstrap.protocol),
                shutdown: AtomicBool::new(false),
                desired_generation,
                desired_worker_command,
                provider_auth,
                auth_recipient_key: None,
                telemetry: Mutex::new(None),
                adoption_catalog: std::sync::OnceLock::new(),
                native_store: Mutex::new(None),
                turn_ends: Mutex::new(None),
                account_gate: account_gate::AccountGate::default(),
                recovery_fences: Mutex::new(HashMap::new()),
                recovery_fence_counter: AtomicU64::new(0),
                projection_fence: Mutex::new(false),
                teardown_notice_wake: Mutex::new(None),
                btw: btw::Channel::default(),
                handoff: handoff::Channel::default(),
                wrap_up: wrap_up::WrapUpState::default(),
            }),
            notify_rx: Mutex::new(Some(notify_rx)),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(hub: Hub, workers: Vec<WorkerSnapshot>) -> Arc<Self> {
        let (left, _right) = UnixStream::pair().expect("test runtime socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers,
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        Self::new(
            hub,
            &bootstrap,
            "test-generation".to_owned(),
            Some("/bin/false".to_owned()),
        )
    }

    #[cfg(test)]
    fn shared_mut_for_test(&mut self) -> &mut Arc<Shared> {
        &mut self.shared
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn pending_for_test(&self) -> Vec<CoreCommand> {
        self.shared.pending.lock().values().cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn cleared_worker_for_test(&self, session_id: &str) {
        self.shared.cleared_workers.lock().insert(session_id.into());
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_native_transport_test(hub: Hub, recipient: String) -> Arc<Self> {
        let mut runtime = Self::for_test(hub, vec![]);
        let runtime_mut = Arc::get_mut(&mut runtime).unwrap();
        Arc::get_mut(&mut runtime_mut.shared)
            .unwrap()
            .auth_recipient_key = Some(recipient);
        runtime
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn connect_for_test(&self) {
        self.shared
            .account_stop_epoch
            .fetch_add(1, Ordering::AcqRel);
        self.shared.connected.store(true, Ordering::Release);
    }

    #[cfg(any(test, all(feature = "test-support", feature = "machine-host")))]
    pub async fn project_trace_fixture(&self, frame: Frame) {
        handle_frame(&self.shared, frame, &mut tokio::io::sink())
            .await
            .unwrap();
    }

    /// Start the reconnecting I/O pump after Hub restore and all side-effect
    /// consumers (dispatcher/scheduler) are wired.
    pub fn start(self: &Arc<Self>, bootstrap: RemoteBootstrap) {
        let Some(notify_rx) = self.notify_rx.lock().take() else {
            return;
        };
        let shared = Arc::clone(&self.shared);
        tokio::spawn(async move {
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
            shared.protocol.store(bootstrap.protocol, Ordering::Release);
            pump_observation::observe_phase!(
                shared.pump_observation,
                "startup_inventory",
                merge_worker_snapshots_with_protocol(
                    &shared,
                    bootstrap.workers,
                    bootstrap.protocol
                )
            );
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
            Box::pin(connection_manager(
                shared,
                notify_rx,
                Some((
                    bootstrap.reader,
                    bootstrap.writer,
                    bootstrap.buffered,
                    bootstrap.protocol,
                )),
            ))
            .await;
        });
        let runtime = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut watch = startup_watch::StartupWatch::default();
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let Some(runtime) = runtime.upgrade() else {
                    return;
                };
                if runtime.shared.shutdown.load(Ordering::Acquire) {
                    return;
                }
                runtime.recover_stalled_startups(&mut watch, tokio::time::Instant::now());
                runtime.settle_interrupted_reloads(Duration::ZERO);
                runtime.refresh_pending_delivery();
                runtime.refresh_wrap_up_steering();
            }
        });
    }

    /// Have the pump look at them, as if `later` had passed already. See
    /// [`interrupted_reload`].
    pub fn settle_interrupted_reloads(&self, later: Duration) {
        self.shared.interrupted_reloads.ask(later);
        let _ = self.shared.notify.send(());
    }

    /// Whether the pump has not looked yet.
    #[cfg(any(test, feature = "test-support"))]
    pub fn interrupted_reloads_asked(&self) -> bool {
        self.shared.interrupted_reloads.asked()
    }

    /// Content-free reader-stage evidence when the local runtime tunnel stalls.
    pub fn pump_progress(&self) -> pump_observation::PumpProgress {
        self.shared.pump_observation.snapshot()
    }

    /// Refresh admission evidence on a live but quiet connection. Adoption only
    /// asks the broker for its existing owner; it cannot replay a prompt or
    /// launch a replacement. Ordinary command wakeups remain write-once.
    fn refresh_pending_delivery(&self) {
        if !self.connected() {
            return;
        }
        let sessions: HashSet<String> = self
            .shared
            .pending
            .lock()
            .values()
            .filter_map(|command| match command {
                CoreCommand::Prompt { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .collect();
        for id in sessions {
            // A concurrent reset must supersede this probe, never be replaced
            // by an adoption carrying its old launch metadata.
            let resetting = self.shared.resetting.lock();
            if resetting.contains(&id) {
                continue;
            }
            let key = format!("ensure:{id}");
            let declaration = self.shared.declarations.lock().get(&id).cloned();
            if let Some(mut session) = declaration {
                session.adopt_only = true;
                let mut pending = self.shared.pending.lock();
                if !pending.contains_key(&key) {
                    pending.insert(key, CoreCommand::EnsureSession { session });
                    let _ = self.shared.notify.send(());
                }
            }
        }
    }

    /// See [`startup_watch`]. A disconnected runtime replays everything in
    /// flight on reconnect, so only a connected one judges stalls.
    fn recover_stalled_startups(
        &self,
        watch: &mut startup_watch::StartupWatch,
        now: tokio::time::Instant,
    ) {
        if !self.connected() {
            return;
        }
        let declared: Vec<String> = self.shared.declarations.lock().keys().cloned().collect();
        let mut in_flight: HashSet<String> = self
            .shared
            .pending
            .lock()
            .values()
            .filter_map(|command| command.session_id().map(str::to_owned))
            .collect();
        in_flight.extend(self.shared.resetting.lock().iter().cloned());
        let actions = watch.observe(
            now,
            declared
                .iter()
                .map(|session_id| startup_watch::Observation {
                    session_id,
                    starting: self.shared.hub.status(session_id) == Some(Status::Starting),
                    in_flight: in_flight.contains(session_id),
                }),
        );
        for action in actions {
            match action {
                startup_watch::Action::Relaunch(session_id) => {
                    let declaration = self.shared.declarations.lock().get(&session_id).cloned();
                    if let Some(declaration) = declaration {
                        tracing::warn!(
                            session = %session_id,
                            "session startup stalled with nothing in flight; re-issuing its launch"
                        );
                        self.reset(declaration);
                    }
                }
                startup_watch::Action::Fail(session_id) => {
                    if self.shared.hub.status(&session_id) != Some(Status::Starting) {
                        continue;
                    }
                    tracing::warn!(
                        session = %session_id,
                        "session startup stalled again; reporting it crashed"
                    );
                    self.shared.hub.set_status(
                        &session_id,
                        Status::Crashed,
                        Some("startup did not complete on the Machine".to_owned()),
                    );
                }
            }
        }
    }

    #[must_use]
    pub fn connected(&self) -> bool {
        self.shared.connected.load(Ordering::Acquire)
    }

    /// Connection age alone cannot prove a surviving worker is absent.
    pub fn inventory_settled(&self) -> bool {
        self.connected()
            && self.shared.inventory_seen.load(Ordering::Acquire)
            && self.shared.pending_inventory.lock().is_empty()
            && self.shared.pending_worker_events.lock().is_empty()
    }

    /// Whether the Machine has said that it has no worker for this session.
    /// Before its first inventory is read, after it connects, a missing worker
    /// only means that nobody asked yet.
    #[must_use]
    pub fn reports_no_worker(&self, session_id: &str) -> bool {
        self.connected()
            && self.shared.inventory_seen.load(Ordering::Acquire)
            && !self
                .shared
                .pending_inventory
                .lock()
                .contains_key(session_id)
            && !self
                .shared
                .pending_worker_events
                .lock()
                .contains_key(session_id)
            && !self.has_worker(session_id)
    }

    /// The state between a connection and the Machine's first inventory.
    #[cfg(any(test, feature = "test-support"))]
    pub fn await_inventory_for_test(&self, awaiting: bool) {
        let seen = &self.shared.inventory_seen;
        seen.store(!awaiting, Ordering::Release);
    }

    /// Negotiated runtime broker protocol (zero before the first handshake).
    pub fn protocol(&self) -> u16 {
        self.shared.protocol.load(Ordering::Acquire)
    }

    /// The latest snapshot this runtime holds for `session_id`, connected
    /// or retained. Read-only evidence, never permission to act.
    #[must_use]
    pub fn worker_snapshot(&self, session_id: &str) -> Option<WorkerSnapshot> {
        self.shared.workers.lock().get(session_id).cloned()
    }

    /// Whether a command for the session is still on its way to the Machine.
    #[must_use]
    pub fn has_command_for(&self, session_id: &str) -> bool {
        let pending = self.shared.pending.lock();
        (pending.values()).any(|command| command.session_id() == Some(session_id))
    }

    /// The connected worker's actual options, never the Hub's optimistic UI
    /// projection. A selected preset is not evidence that the native runtime
    /// applied it, and retained snapshots cannot admit a new managed prompt.
    pub fn observed_configuration(&self, session_id: &str) -> Option<serde_json::Value> {
        if !self.connected() || self.shared.config_startups.lock().contains(session_id) {
            return None;
        }
        let workers = self.shared.workers.lock();
        let worker = workers.get(session_id)?;
        if self.shared.resetting.lock().contains(session_id)
            || !worker.has_connected_owner()
            || !matches!(worker.state, WorkerState::Running | WorkerState::Busy)
        {
            return None;
        }
        worker.config_options.clone()
    }

    pub fn execution_owner_matches(
        &self,
        request: &crate::execution_protocol::RuntimeRequest,
    ) -> bool {
        snapshot::execution_owner_matches(&self.shared, request)
    }

    /// Verify that an unmanaged runtime worker matching `(session_id, worker_epoch,
    /// turn_id, scope)` is currently alive, not draining, and actively running that
    /// exact turn.
    #[must_use]
    pub fn post_edit_owner_matches(
        &self,
        session_id: &str,
        worker_epoch: &str,
        turn_id: &str,
        scope: &crate::post_edit_inspect::PostEditScope,
    ) -> bool {
        self.connected()
            && self
                .shared
                .workers
                .lock()
                .get(session_id)
                .is_some_and(|worker| {
                    worker.worker_epoch == worker_epoch
                        && !worker.drain_requested
                        && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                        && worker.current_turn_id.as_deref() == Some(turn_id)
                        && worker
                            .launch
                            .as_ref()
                            .and_then(|launch| launch.execution_binding.as_ref())
                            .and_then(|binding| binding.decode().ok())
                            .is_some_and(|binding| {
                                binding.managed.is_none()
                                    && scope.matches_parts(
                                        &binding.id,
                                        binding.revision,
                                        &binding.environment.incarnation,
                                    )
                            })
                })
    }

    /// `(provider, sha256:<hex>)` Provider generations the Machine's reported
    /// workers were launched with. A worker can outlive its session record's
    /// pin (a cutover relaunch, a surviving worker reconciled only after a
    /// reconnect), so generation retention keeps these as well.
    #[must_use]
    pub fn worker_provider_generations(&self) -> BTreeSet<(String, String)> {
        self.shared
            .workers
            .lock()
            .values()
            .filter_map(|worker| worker.launch.as_ref())
            .filter(|launch| !launch.provider_generation_digest.is_empty())
            .map(|launch| {
                (
                    launch.provider.clone(),
                    launch.provider_generation_digest.clone(),
                )
            })
            .collect()
    }

    /// Whether the Machine still has the worker of a cleared conversation, and
    /// nothing replaces it yet.
    #[must_use]
    pub fn has_cleared_worker(&self, session_id: &str) -> bool {
        !self.shared.resetting.lock().contains(session_id)
            && self.shared.cleared_workers.lock().contains(session_id)
    }

    #[must_use]
    pub fn worker_matches_cwd(&self, session_id: &str, cwd: &str) -> bool {
        self.shared
            .workers
            .lock()
            .get(session_id)
            .and_then(|worker| worker.launch.as_ref())
            .is_some_and(|session| session.cwd == cwd)
    }

    #[must_use]
    pub fn stats(&self) -> RemoteRuntimeStats {
        let workers = self.shared.workers.lock();
        RemoteRuntimeStats {
            workers: workers.len(),
            busy_workers: workers
                .values()
                .filter(|worker| worker.state == WorkerState::Busy)
                .count(),
            draining_workers: workers
                .values()
                .filter(|worker| worker.state == WorkerState::Draining || worker.drain_requested)
                .count(),
            handoff_workers: workers
                .values()
                .filter(|worker| {
                    matches!(worker.state, WorkerState::Starting | WorkerState::Draining)
                        || (worker.drain_requested && worker.state == WorkerState::Running)
                })
                .count(),
            pending_commands: self.shared.pending.lock().len(),
        }
    }

    /// Content-free evidence for the host Operator; never exposes prompt bodies.
    pub fn delivery_diagnostics(&self, session_id: &str) -> serde_json::Value {
        let prompts: Vec<_> = self
            .shared
            .pending
            .lock()
            .iter()
            .filter_map(|(id, command)| match command {
                CoreCommand::Prompt {
                    session_id: owner,
                    turn_id,
                    ..
                } if owner == session_id => Some((id.clone(), turn_id.clone())),
                _ => None,
            })
            .collect();
        let sent = self.shared.sent.lock();
        let prompts: Vec<_> = prompts
            .into_iter()
            .map(|(id, turn)| {
                serde_json::json!({
                    "written_to_connection": sent.contains(&id), "command_id": id, "turn_id": turn,
                })
            })
            .collect();
        drop(sent);
        let worker = self.shared.workers.lock().get(session_id).map(|worker| {
            serde_json::json!({
                "epoch": worker.worker_epoch, "state": worker.state,
                "current_turn_id": worker.current_turn_id,
                "pending_prompt_count": worker.pending_prompt_count,
                "has_config_options": worker.config_options.is_some(),
                "drain_requested": worker.drain_requested,
                "reports_worker_pins": worker.reports_worker_pins,
                "background_tasks": worker.background_tasks,
                "worker_pinned_background_tasks": worker.worker_pinned_background_tasks,
                "has_worker_pins": worker.has_worker_pins(),
            })
        });
        let current_turn: Vec<_> = self
            .shared
            .steering
            .lock()
            .keys()
            .filter(|(session, _)| session == session_id)
            .map(|(_, cmid)| cmid.clone())
            .collect();
        serde_json::json!({
            "connected": self.connected(), "pending_prompts": prompts,
            "pending_current_turn": current_turn, "worker": worker,
            "waiting_configuration": self.shared.config_startups.lock().contains(session_id),
            "resetting": self.shared.resetting.lock().contains(session_id),
            "dispatch_guard": self.shared.hub.session_has_in_flight_prompt(session_id),
        })
    }

    pub fn ensure(&self, mut session: StartSession) {
        session.adopt_only = false;
        if session.generation.is_empty() {
            session
                .generation
                .clone_from(&self.shared.desired_generation);
        }
        let session_id = session.session_id.clone();
        let withdrawn = self.shared.pending.lock().cancel_unsent_hibernation(
            &session_id,
            &self.shared.sent.lock(),
            &self.shared.attempted_sends.lock(),
        );
        snapshot::clear_departing_cleanup_by_ids(&self.shared, &session_id, &withdrawn);
        snapshot::discard_pending_crashed_drain(&self.shared, &session_id, false);
        let key = format!("ensure:{session_id}");
        if !self.has_worker(&session_id) {
            self.shared
                .config_startups
                .lock()
                .insert(session_id.clone());
            self.shared.config_sync_epochs.lock().remove(&session_id);
        }
        // A cold launch carrying initial preferences may already apply them
        // in its session request. Wait for the actual option snapshot rather
        // than queueing redundant SetConfigOption RPCs ahead of it. The same
        // startup fence and config sync still reconcile older workers/agents.
        let defer_config_replay = session
            .initial_config_preferences
            .as_ref()
            .is_some_and(|preferences| !preferences.is_empty())
            && self.shared.config_startups.lock().contains(&session_id);
        // Recovery and reset own the replacement launch. An ordinary ensure
        // racing that command would try to adopt the old worker with the new
        // execution binding before the replacement has acknowledged readiness.
        if !self.shared.resetting.lock().contains(&session_id) {
            self.queue(key, CoreCommand::EnsureSession { session });
        }
        // Queue session-owned preferences before any prompt. Validate them
        // against a live or persisted options snapshot when one exists; a
        // truly fresh session has no snapshot yet, so its provider-authored
        // defaults are queued optimistically until ACP answers authoritatively.
        if !defer_config_replay {
            queue_persisted_config_for_session(&self.shared, &session_id, false);
        }
    }

    /// Revive a dormant session the client just opened. The Machine reports
    /// `Starting` only after Provider verification and worker spawn, which
    /// takes seconds on slower hosts; project it now so the client shows
    /// progress for the whole launch instead of an idle session.
    pub fn revive(&self, session: StartSession) {
        let session_id = session.session_id.clone();
        self.shared
            .optimistic_revivals
            .lock()
            .insert(session_id.clone());
        self.shared
            .hub
            .set_status(&session_id, Status::Starting, None);
        self.ensure(session);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prompt(
        &self,
        session_id: &str,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
    ) -> String {
        self.prompt_traced(session_id, content, cmid, None)
    }

    pub fn attach_telemetry(
        &self,
        machine: String,
        telemetry: crate::observability::Observability,
    ) {
        *self.shared.telemetry.lock() = Some((machine, telemetry));
    }

    pub fn set_teardown_notice_wake(&self, wake: TeardownNoticeWake) {
        *self.shared.teardown_notice_wake.lock() = Some(wake);
    }

    /// Whether execution recovery's durable parking failed for `session_id`
    /// and a subsequent recovery retry has not yet superseded it.
    #[must_use]
    pub fn recovery_failed(&self, session_id: &str) -> bool {
        self.shared
            .recovery_fences
            .lock()
            .get(session_id)
            .is_some_and(|fence| fence.state == notice_recovery::RecoveryFenceState::Failed)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn send_native_test<W: tokio::io::AsyncWrite + Unpin + Send>(
        &self,
        writer: &mut W,
        command: CoreCommand,
    ) -> Result<bool> {
        Ok(
            native_admission::send(&self.shared, writer, None, command).await?
                == native_admission::SendOutcome::Sent,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn snapshot_native_test(&self, worker: WorkerSnapshot) -> bool {
        self.shared.workers.lock().clear();
        let id = worker.session_id.clone();
        let mut out = Vec::new();
        let handled = handle_frame(
            &self.shared,
            Frame::Snapshot {
                worker: Box::new(worker),
            },
            &mut out,
        );
        Box::pin(handled).await.unwrap();
        self.shared.workers.lock().contains_key(&id)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn event_native_test(
        &self,
        worker: &WorkerSnapshot,
        cached: bool,
        epoch: &str,
    ) -> bool {
        self.shared.workers.lock().clear();
        if cached {
            self.shared
                .workers
                .lock()
                .insert(worker.session_id.clone(), worker.clone());
        }
        let projected = AtomicBool::new(false);
        let admitted = native_admission::event(
            &self.shared,
            &worker.session_id,
            epoch,
            crate::store::provider_accounts::portable::PortableCall::Other,
            || {
                projected.store(true, Ordering::Release);
            },
        )
        .await
            == native_admission::EventAdmission::Admitted;
        assert_eq!(admitted, projected.load(Ordering::Acquire));
        admitted
    }

    pub fn prompt_traced(
        &self,
        session_id: &str,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        trace: Option<crate::runtime_trace::TraceCarrier>,
    ) -> String {
        self.try_prompt_traced(session_id, content, cmid, trace)
            .unwrap_or_default()
    }

    /// Queue a prompt command atomically against `disconnect()`'s shutdown fence
    /// and execution recovery's failed-parking fence. Returns `Err` synchronously
    /// if this runtime was already disconnected or recovery failed so callers can
    /// release any dispatch claim and requeue immediately.
    pub fn try_prompt_traced(
        &self,
        session_id: &str,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        trace: Option<crate::runtime_trace::TraceCarrier>,
    ) -> std::result::Result<String, String> {
        self.try_prompt_traced_with_command_id(session_id, content, cmid, trace, None)
    }

    /// Same as [`Self::try_prompt_traced`], binding a caller-supplied durable
    /// `command_id` (used for `call-notice:` dispatches so worker non-delivery
    /// receipts authenticate against the persisted dispatch attempt).
    pub fn revive_and_try_prompt_traced_with_command_id(
        &self,
        session: StartSession,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        trace: Option<crate::runtime_trace::TraceCarrier>,
        explicit_command_id: Option<String>,
    ) -> std::result::Result<String, String> {
        let command_id = explicit_command_id.unwrap_or_else(|| self.next_id("cmd"));
        let turn_id = self.next_turn_id();
        notice_recovery::revive_and_try_prompt(
            &self.shared,
            session,
            command_id,
            turn_id,
            content,
            cmid,
            trace,
        )
    }

    pub fn try_prompt_traced_with_command_id(
        &self,
        session_id: &str,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        trace: Option<crate::runtime_trace::TraceCarrier>,
        explicit_command_id: Option<String>,
    ) -> std::result::Result<String, String> {
        let command_id = explicit_command_id.unwrap_or_else(|| self.next_id("cmd"));
        let turn_id = self.next_turn_id();
        // The echo would otherwise carry every image back across the Machine
        // link, holding the prompt on "Sending…" while the turn already runs.
        let echo_artifacts = self.shared.hub.store_prompt_images(&content);
        let tracked = prompt_tracking::prepare_sent_prompt(
            &self.shared.hub,
            session_id,
            &turn_id,
            cmid.as_deref(),
            &content,
        );
        prompt_tracking::admit_and_track_prompt(&self.shared, session_id, &command_id, tracked)?;
        if let Err(error) = self.try_queue(
            command_id.clone(),
            CoreCommand::Prompt {
                session_id: session_id.to_owned(),
                command_id: command_id.clone(),
                turn_id,
                content,
                cmid,
                trace,
                echo_artifacts,
                observe_subagents: true,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        ) {
            prompt_tracking::retire_command(&self.shared, session_id, &command_id);
            return Err(error);
        }
        prompt_tracking::start_prompt_commit_waiter(&self.shared, &command_id);
        Ok(command_id)
    }

    pub fn delivery_controls(&self, session_id: &str) -> crate::runtime_wire::DeliveryControls {
        if !self.connected() {
            return crate::runtime_wire::DeliveryControls::default();
        }
        self.shared
            .workers
            .lock()
            .get(session_id)
            .map_or_default(|worker| {
                let mut controls = worker.delivery_controls.clone();
                // Keep the version for idle hold release, even when drained.
                controls.next_checkpoint &= worker.draining_current_turn_supported();
                controls
            })
    }

    pub fn delivery_target(
        &self,
        session_id: &str,
    ) -> Option<crate::send_delivery::DeliveryTarget> {
        if !self.connected() {
            return None;
        }
        let workers = self.shared.workers.lock();
        let worker = workers.get(session_id).filter(|w| live_delivery_owner(w))?;
        Some(crate::send_delivery::DeliveryTarget {
            worker_epoch: worker.worker_epoch.clone(),
            turn_id: worker.delivery_turn_id()?.to_owned(),
        })
    }

    /// Requires durable caller admission before entry. A timeout never admits
    /// a replacement prompt; its original receipt remains uncertain.
    #[cfg(any(test, feature = "test-support"))]
    pub fn start_steer(
        &self,
        session_id: &str,
        content: Vec<serde_json::Value>,
        cmid: String,
    ) -> Result<SteeringDelivery, String> {
        self.start_steer_targeted(session_id, content, cmid, None, false)
    }

    pub fn start_steer_targeted(
        &self,
        session_id: &str,
        content: Vec<serde_json::Value>,
        cmid: String,
        target: Option<&crate::send_delivery::DeliveryTarget>,
        next_checkpoint: bool,
    ) -> Result<SteeringDelivery, String> {
        if !self.connected() {
            return Err("runtime is disconnected".into());
        }
        let worker = self
            .worker_snapshot(session_id)
            .ok_or("session has no live worker")?;
        if !worker.supports_current_turn || !live_delivery_owner(&worker) {
            return Err("current-turn delivery is unavailable in this running worker".into());
        }
        if next_checkpoint
            && (worker.delivery_controls.version == 0 || !worker.delivery_controls.next_checkpoint)
        {
            return Err("next checkpoint is unavailable in this running worker".into());
        }
        let turn_id = worker
            .delivery_turn_id()
            .ok_or("session has no current turn")?
            .to_owned();
        if target.is_some_and(|expected| {
            expected.worker_epoch != worker.worker_epoch || expected.turn_id != turn_id
        }) {
            return Err("delivery target expired; choose a mode for the current turn".into());
        }
        let key = (session_id.to_owned(), cmid.clone());
        let (tx, rx) = oneshot::channel();
        {
            let mut steering = self.shared.steering.lock();
            if steering.keys().any(|(session, _)| session == session_id) {
                return Err("current-turn delivery is already pending".into());
            }
            steering.insert(key.clone(), tx);
        }
        let command_id = self.next_id("steer");
        self.queue(
            command_id.clone(),
            CoreCommand::Steer {
                session_id: session_id.to_owned(),
                command_id: command_id.clone(),
                worker_epoch: worker.worker_epoch,
                turn_id,
                content,
                cmid,
                next_checkpoint,
            },
        );
        Ok(SteeringDelivery {
            shared: Arc::clone(&self.shared),
            key,
            command_id,
            receiver: Some(rx),
        })
    }

    pub fn delivery_turn_finished(
        &self,
        session_id: &str,
        target: &crate::send_delivery::DeliveryTarget,
    ) -> Result<bool, String> {
        if !self.connected() {
            return Err("runtime disconnected".into());
        }
        let workers = self.shared.workers.lock();
        let worker = workers.get(session_id).ok_or("worker unavailable")?;
        // A later drain can bar new delivery without invalidating settlement
        // of a cancellation sent to this worker before the drain.
        if worker.worker_epoch != target.worker_epoch || worker.crashed_drain_active {
            return Err("worker changed".into());
        }
        match worker.current_turn_id.as_deref() {
            Some(turn) if turn != target.turn_id => Err("turn changed".into()),
            None if matches!(worker.state, WorkerState::Running | WorkerState::Draining) => {
                Ok(true)
            }
            Some(_) | None => Ok(false),
        }
    }

    pub fn cancel(&self, session_id: &str) {
        // A held prompt has not reached ACP: cancelling only the idle worker
        // would let it run later. Record the cancelled turn without its RPC.
        let cancelled = {
            let startups = self.shared.config_startups.lock();
            if startups.contains(session_id) {
                take_unattempted_pending_prompts(&self.shared, session_id)
            } else {
                Vec::new()
            }
        };
        for command in cancelled {
            let CoreCommand::Prompt { content, cmid, .. } = command else {
                unreachable!("only prompts withdrawn")
            };
            let recorded = cmid
                .as_deref()
                .and_then(|c| self.shared.hub.prompt_dispatch_origin(session_id, c));
            for (index, content) in content.into_iter().enumerate() {
                let mut update =
                    serde_json::json!({"sessionUpdate":"user_message_chunk", "content":content});
                if let Some(origin) = recorded.as_ref() {
                    crate::prompt_origin::apply_authoritative_prompt_origin(&mut update, origin);
                } else {
                    let origin = crate::prompt_origin::origin_from_cmid(cmid.as_deref());
                    crate::prompt_origin::apply_prompt_origin(&mut update, &origin);
                }
                self.shared.hub.push_tagged(
                    session_id,
                    Event::Update { update },
                    if index == 0 { cmid.clone() } else { None },
                );
            }
            self.shared.hub.push(
                session_id,
                Event::TurnEnd {
                    usage: None,
                    stop_reason: "Cancelled".to_owned(),
                },
            );
        }
        let command_id = self.next_id("cancel");
        self.queue(
            command_id.clone(),
            CoreCommand::Cancel {
                session_id: session_id.to_owned(),
                command_id,
            },
        );
    }

    /// Stop one ACP subagent of the session's live worker, leaving its turn
    /// running. Refused, never queued for later, when the connected Machine or
    /// worker cannot carry it: a late stop could reach a later run.
    pub fn cancel_subagent(
        &self,
        session_id: &str,
        subagent_session_id: &str,
    ) -> Result<(), String> {
        if !subagent_cancel_supported(&self.shared) {
            return Err(
                "the connected Machine cannot stop a single subagent; update it first".into(),
            );
        }
        if !self.connected() {
            return Err("runtime is disconnected".into());
        }
        let supported = self
            .shared
            .workers
            .lock()
            .get(session_id)
            .is_some_and(|worker| worker.has_connected_owner() && worker.supports_subagent_cancel);
        if !supported {
            return Err("this session's worker cannot stop a single subagent".into());
        }
        let command_id = self.next_id("cancel-subagent");
        self.queue(
            command_id.clone(),
            CoreCommand::CancelSubagent {
                session_id: session_id.to_owned(),
                command_id,
                subagent_session_id: subagent_session_id.to_owned(),
            },
        );
        Ok(())
    }

    pub fn can_cancel_acp_terminal(&self, session: &str, worker_epoch: &str) -> bool {
        protocol_gate::terminal_cancel_supported(&self.shared)
            && self.connected()
            && !self.shared.resetting.lock().contains(session)
            && self.worker_snapshot(session).is_some_and(|worker| {
                worker.worker_epoch == worker_epoch
                    && worker.has_connected_owner()
                    && !worker.drain_requested
                    && matches!(worker.state, WorkerState::Running | WorkerState::Busy)
                    && self.shared.hub.matches_stop_target(&worker)
            })
    }

    pub fn start_cancel_acp_terminal(
        &self,
        session: &str,
        command_id: String,
        target: crate::runtime_wire::worker_task::TerminalTarget,
    ) -> Result<SteeringDelivery, String> {
        if !self.can_cancel_acp_terminal(session, &target.worker_epoch) {
            return Err("the terminal's worker is unavailable".into());
        }
        let key = (session.to_owned(), command_id.clone());
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.shared.steering.lock();
            if pending.contains_key(&key) {
                return Err("terminal cancellation is already pending".into());
            }
            pending.insert(key.clone(), tx);
        }
        self.queue(
            command_id.clone(),
            CoreCommand::CancelAcpTerminal {
                session_id: session.to_owned(),
                command_id: command_id.clone(),
                target,
            },
        );
        Ok(SteeringDelivery {
            shared: Arc::clone(&self.shared),
            key,
            command_id,
            receiver: Some(rx),
        })
    }

    pub fn permission(&self, session_id: &str, request_id: String, option_id: Option<String>) {
        let command_id = self.next_id("permission");
        self.queue(
            command_id.clone(),
            CoreCommand::Permission {
                session_id: session_id.to_owned(),
                command_id,
                request_id,
                option_id,
            },
        );
    }

    pub fn set_config_option(&self, session_id: &str, config_id: &str, value: serde_json::Value) {
        queue_config_value(&self.shared, session_id, config_id, value);
    }

    pub fn stop(&self, session_id: &str) {
        snapshot::discard_pending_crashed_drain(&self.shared, session_id, true);
        fail_config_startup(
            &self.shared,
            session_id,
            "session stopped before configuration completed",
        );
        self.shared.declarations.lock().remove(session_id);
        self.shared.config_sync_epochs.lock().remove(session_id);
        let command_id = self.next_id("stop");
        self.queue(
            command_id.clone(),
            CoreCommand::StopSession {
                session_id: session_id.to_owned(),
                command_id,
            },
        );
    }

    pub fn reset(&self, mut session: StartSession) {
        // The declaration must reach Machine before the reset-flavoured stop,
        // but it must not start a replacement of its own. The reset command is
        // the single owner of fencing the old unit and launching the new one.
        // Without `adopt_only`, EnsureSession can briefly spawn a worker that
        // reset_session immediately stops again.
        session.adopt_only = true;
        if session.generation.is_empty() {
            session
                .generation
                .clone_from(&self.shared.desired_generation);
        }
        let session_id = session.session_id.clone();
        let defer_config_replay = session
            .initial_config_preferences
            .as_ref()
            .is_some_and(|preferences| !preferences.is_empty());
        let withdrawn = self.shared.pending.lock().cancel_unsent_hibernation(
            &session_id,
            &self.shared.sent.lock(),
            &self.shared.attempted_sends.lock(),
        );
        snapshot::clear_departing_cleanup_by_ids(&self.shared, &session_id, &withdrawn);
        snapshot::discard_pending_crashed_drain(&self.shared, &session_id, false);
        let same_provider_release =
            self.shared
                .workers
                .lock()
                .get(&session_id)
                .is_some_and(|worker| {
                    worker.launch.as_ref().is_some_and(|previous| {
                        previous.provider_generation_digest == session.provider_generation_digest
                            && previous.provider_version == session.provider_version
                    })
                });
        begin_reset(&self.shared, &session_id);
        self.shared
            .config_startups
            .lock()
            .insert(session_id.clone());
        self.shared.config_sync_epochs.lock().remove(&session_id);
        if !same_provider_release {
            // A lost acknowledgement can leave old-release values queued for
            // retry. Keep durable preferences, but rebuild their commands only
            // after the replacement advertises its own supported options.
            discard_pending_config(&self.shared, &session_id);
        }
        self.shared
            .declarations
            .lock()
            .insert(session_id.clone(), session.clone());
        // Declared adopt-only before the reset stop, which waits with it for its MCP
        // plan (reset_admission), so Machine relaunches from this specification.
        // Enqueue both commands and record the active reset owner atomically so a
        // racing admission denial never observes a half-staged replacement reset.
        let ensure_key = format!("ensure:{session_id}");
        let command_id = self.next_id("reset");
        let ensure_cmd = CoreCommand::EnsureSession { session };
        let stop_cmd = CoreCommand::StopSession {
            session_id: session_id.clone(),
            command_id: command_id.clone(),
        };
        snapshot::capture_departing_cleanup_for_command(&self.shared, &ensure_cmd);
        snapshot::capture_departing_cleanup_for_command(&self.shared, &stop_cmd);
        notice_recovery::refresh_recovery_fence_for_reset(&self.shared, &session_id, &command_id);
        reset_admission::stage_reset_commands(
            &self.shared,
            &session_id,
            ensure_key,
            ensure_cmd,
            command_id,
            stop_cmd,
        );
        // Cross-version reloads must wait for the replacement's own option
        // snapshot. With a launch hint, even same-release reloading waits for
        // that snapshot so it needn't set values the adapter already applied.
        if same_provider_release && !defer_config_replay {
            queue_persisted_config_for_session(&self.shared, &session_id, true);
        }
        let _ = self.shared.notify.send(());
    }

    /// Install the runtime reset fence BEFORE `Hub::begin_provider_reload`
    /// publishes the target release in Hub so no live worker snapshot can race
    /// into restart recovery between Hub mutation and `runtime.reset` (R3-H4).
    /// Dropping the returned guard without disarming reverts the pre-fence if
    /// `begin_provider_reload` fails.
    pub fn begin_reload_fence(&self, session_id: &str) -> ReloadFenceGuard {
        let generation = begin_reset(&self.shared, session_id);
        ReloadFenceGuard::new(Arc::clone(&self.shared), session_id.to_owned(), generation)
    }

    pub fn worker_matches_execution(
        &self,
        session_id: &str,
        binding: &crate::execution_environment::BindingV1,
    ) -> bool {
        self.worker_execution_binding(session_id).as_ref() == Some(binding)
    }

    pub fn worker_execution_binding(
        &self,
        session_id: &str,
    ) -> Option<crate::execution_environment::BindingV1> {
        self.shared
            .workers
            .lock()
            .get(session_id)
            .and_then(|worker| worker.launch.as_ref())
            .and_then(|launch| launch.execution_binding.as_ref())
            .and_then(|record| record.decode().ok())
    }

    pub fn recover_execution(
        &self,
        session: StartSession,
        intent: crate::execution_environment::RecoveryV1,
    ) -> std::result::Result<(), String> {
        notice_recovery::recover_execution_durable(&self.shared, session, Some(intent))
    }

    pub fn retry_execution_recovery(
        &self,
        session: StartSession,
    ) -> std::result::Result<(), String> {
        notice_recovery::recover_execution_durable(&self.shared, session, None)
    }

    /// Stop accepting a deployment boundary only after every command already
    /// handed off by the Hub has been acknowledged by its worker. If the
    /// runtime stays unavailable through the deadline, return prompts to the
    /// durable Hub queue before the Store writer is closed.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn graceful_shutdown(&self, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        while !self.shared.pending.lock().is_empty() && tokio::time::Instant::now() < deadline {
            let _ = self.shared.notify.send(());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let broker_owns_sent = self.connected();
        let sent = self.shared.sent.lock().clone();
        self.shared.shutdown.store(true, Ordering::Release);
        let _ = self.shared.notify.send(());

        let pending = self.shared.pending.lock().drain_commands();
        for (key, command) in pending {
            let Some(session_id) = command.session_id().map(str::to_owned) else {
                continue;
            };
            if matches!(command, CoreCommand::Prompt { .. })
                && !(broker_owns_sent && sent.contains(&key))
            {
                notice_recovery::requeue_rejected_command(
                    &self.shared,
                    &session_id,
                    Some(command),
                    Some(
                        "runtime unavailable during shutdown; prompt returned to queue".to_owned(),
                    ),
                );
            }
        }
        self.shared.in_flight_prompts.lock().clear();
    }

    /// Fence a disconnected Machine runtime and drop any direct hint channel.
    pub fn disconnect(&self) {
        {
            let mut fenced = self.shared.projection_fence.lock();
            *fenced = true;
            self.shared.shutdown.store(true, Ordering::Release);
            self.shared.connected.store(false, Ordering::Release);
            self.shared.wrap_up.clear_hint_tx();
        }
        let _ = self.shared.notify.send(());
        notice_recovery::requeue_unsent_notices_on_disconnect(&self.shared);
        notice_recovery::recover_pending_prompts_on_disconnect(&self.shared);
        self.shared.in_flight_prompts.lock().clear();
        self.shared.hub.clear_recoverable_live_workers_for_machine(
            self.shared.machine_id.as_deref(),
            &HashSet::new(),
        );
    }

    fn try_queue(&self, key: String, command: CoreCommand) -> std::result::Result<(), String> {
        let recovery_fences = self.shared.recovery_fences.lock();
        let mut pending = self.shared.pending.lock();
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err("Machine runtime disconnected before prompt handoff".to_owned());
        }
        if let CoreCommand::Prompt { session_id, .. } = &command
            && recovery_fences
                .get(session_id)
                .is_some_and(|f| f.state == notice_recovery::RecoveryFenceState::Failed)
        {
            return Err(
                "Execution recovery failed; prompt retained until recovery succeeds".to_owned(),
            );
        }
        self.shared.sent.lock().remove(&key);
        pending.insert(key, command);
        drop(pending);
        drop(recovery_fences);
        let _ = self.shared.notify.send(());
        Ok(())
    }

    /// Take back a prompt that still waits here. True only when no byte of it
    /// was written, and then none will be.
    #[must_use]
    pub fn withdraw_unsent_prompt(&self, session_id: &str, command_id: &str) -> bool {
        let shared = &self.shared;
        {
            // `reserve_for_write` marks an attempt under the same lock.
            let mut pending = shared.pending.lock();
            let waits = matches!(pending.get(command_id),
                Some(CoreCommand::Prompt { session_id: owner, .. }) if owner == session_id);
            if !waits
                || shared.sent.lock().contains(command_id)
                || shared.attempted_sends.lock().contains(command_id)
            {
                return false;
            }
            pending.remove(command_id);
            shared.fenced_commands.lock().remove(command_id);
        }
        prompt_tracking::retire_command(shared, session_id, command_id);
        true
    }

    fn queue(&self, key: String, command: CoreCommand) {
        insert_pending(&self.shared, key, command);
        let _ = self.shared.notify.send(());
    }

    fn next_id(&self, prefix: &str) -> String {
        let value = self.shared.command_counter.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{}-{value}", std::process::id())
    }

    fn next_turn_id(&self) -> String {
        let value = self.shared.turn_counter.fetch_add(1, Ordering::Relaxed);
        format!("turn-{}-{value}", std::process::id())
    }
}

fn insert_pending(shared: &Shared, key: String, command: CoreCommand) -> u64 {
    snapshot::capture_departing_cleanup_for_command(shared, &command);
    let mut pending = shared.pending.lock();
    shared.sent.lock().remove(&key);
    pending.insert(key, command)
}

fn seed_counter() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(1)
}

async fn connect_once(
    socket: &Path,
) -> Result<(
    FrameReader<OwnedReadHalf>,
    OwnedWriteHalf,
    Vec<WorkerSnapshot>,
    u16,
)> {
    let stream = UnixStream::connect(socket)
        .await
        .with_context(|| format!("connecting Machine broker socket {}", socket.display()))?;
    let (mut reader, mut writer) = stream.into_split();
    write_broker_frame(
        &mut writer,
        &Frame::Hello {
            role: PeerRole::Core,
            min_protocol: BROKER_PROTOCOL_FLOOR,
            max_protocol: PROTOCOL_VERSION,
            build: env!("CARGO_PKG_VERSION").to_owned(),
            session_id: None,
            worker_epoch: None,
            generation: None,
            executable: None,
            fallback_for: None,
            outer_machine_protocol: Some(crate::machine_protocol::MACHINE_PROTOCOL_VERSION),
            post_edit_http: false,
            accepted_crashed_drain: None,
            reports_worker_pins: false,
        },
    )
    .await?;
    match read_frame(&mut reader).await? {
        Some(Frame::Welcome {
            workers, protocol, ..
        }) => {
            validate_protocol(protocol)?;
            Ok((FrameReader::new(reader), writer, workers, protocol))
        }
        Some(Frame::Reject { reason }) => anyhow::bail!("Machine broker rejected Cowboy: {reason}"),
        Some(other) => anyhow::bail!("unexpected Machine broker handshake frame: {other:?}"),
        None => anyhow::bail!("Machine broker closed during handshake"),
    }
}

async fn connect_once_stream(
    stream: UnixStream,
) -> Result<(
    FrameReader<OwnedReadHalf>,
    OwnedWriteHalf,
    Vec<WorkerSnapshot>,
    u16,
)> {
    let (mut reader, mut writer) = stream.into_split();
    write_broker_frame(
        &mut writer,
        &Frame::Hello {
            role: PeerRole::Core,
            min_protocol: BROKER_PROTOCOL_FLOOR,
            max_protocol: PROTOCOL_VERSION,
            build: env!("CARGO_PKG_VERSION").to_owned(),
            session_id: None,
            worker_epoch: None,
            generation: None,
            executable: None,
            fallback_for: None,
            outer_machine_protocol: None,
            post_edit_http: false,
            accepted_crashed_drain: None,
            reports_worker_pins: false,
        },
    )
    .await?;
    match read_frame(&mut reader).await? {
        Some(Frame::Welcome {
            workers, protocol, ..
        }) => {
            validate_protocol(protocol)?;
            Ok((FrameReader::new(reader), writer, workers, protocol))
        }
        Some(Frame::Reject { reason }) => anyhow::bail!("Machine broker rejected Cowboy: {reason}"),
        Some(other) => anyhow::bail!("unexpected Machine broker handshake frame: {other:?}"),
        None => anyhow::bail!("Machine broker closed during handshake"),
    }
}

/// Let surviving workers converge around every new broker connection, not only
/// process startup. Until this settles, `Shared.workers` intentionally keeps its
/// last snapshot so a Machine broker restart cannot race an `EnsureSession` into
/// spawning a duplicate owner for a still-running turn.
async fn connect_settled(
    socket: &Path,
) -> Result<(
    FrameReader<OwnedReadHalf>,
    OwnedWriteHalf,
    Vec<WorkerSnapshot>,
    Vec<Frame>,
    u16,
)> {
    let (reader, writer, workers, protocol) = connect_once(socket).await?;
    settle_connection(reader, writer, workers, protocol).await
}

async fn connect_settled_stream(
    stream: UnixStream,
) -> Result<(
    FrameReader<OwnedReadHalf>,
    OwnedWriteHalf,
    Vec<WorkerSnapshot>,
    Vec<Frame>,
    u16,
)> {
    let (reader, writer, workers, protocol) = connect_once_stream(stream).await?;
    settle_connection(reader, writer, workers, protocol).await
}

async fn settle_connection(
    mut reader: FrameReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    mut workers: Vec<WorkerSnapshot>,
    protocol: u16,
) -> Result<(
    FrameReader<OwnedReadHalf>,
    OwnedWriteHalf,
    Vec<WorkerSnapshot>,
    Vec<Frame>,
    u16,
)> {
    let mut buffered = Vec::new();
    let mut buffered_bytes = 0;
    let now = tokio::time::Instant::now();
    let minimum_settle = now + Duration::from_millis(500);
    let deadline = now + Duration::from_secs(1);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let quiet = remaining.min(Duration::from_millis(250));
        match tokio::time::timeout(quiet, reader.next()).await {
            Ok(Ok(Some(frame))) => {
                if let Frame::Snapshot { worker } = &frame {
                    if let Some(existing) = workers
                        .iter_mut()
                        .find(|existing| existing.session_id == worker.session_id)
                    {
                        existing.clone_from(worker);
                    } else {
                        workers.push((**worker).clone());
                    }
                }
                buffered_bytes += pump_observation::encoded_bytes(&frame)?;
                buffered.push(frame);
                if buffered.len() >= pump_observation::QUEUE_FRAMES
                    || buffered_bytes
                        > pump_observation::QUEUE_BYTES - crate::runtime_wire::MAX_FRAME_BYTES
                {
                    break;
                }
            }
            Ok(Ok(None)) => anyhow::bail!("Machine broker closed during runtime settle"),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) if tokio::time::Instant::now() < minimum_settle => {}
            Err(_) => break,
        }
    }
    Ok((reader, writer, workers, buffered, protocol))
}

async fn connection_manager(
    shared: Arc<Shared>,
    mut notify_rx: mpsc::UnboundedReceiver<()>,
    mut initial: Option<(FrameReader<OwnedReadHalf>, OwnedWriteHalf, Vec<Frame>, u16)>,
) {
    let mut backoff = BROKER_RECONNECT_INITIAL_DELAY;
    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        let connection = match initial.take() {
            Some(connection) => Ok(connection),
            None => match connect_settled(&shared.socket).await {
                Ok((reader, writer, workers, buffered, protocol)) => {
                    shared.protocol.store(protocol, Ordering::Release);
                    // R3-M13: reconcile reset liveness and prune missing
                    // workers from the handshake Welcome inventory BEFORE
                    // send_declarations runs in `connected`.
                    update_worker_snapshots(&shared, workers, protocol).await;
                    Ok((reader, writer, buffered, protocol))
                }
                Err(error) => Err(error),
            },
        };
        let (reader, writer, buffered, protocol) = match connection {
            Ok(connection) => connection,
            Err(error) => {
                notice_recovery::set_connected(&shared, false);
                let retry_delay = broker_retry_delay(&mut backoff, false);
                tracing::warn!(
                    error = %error,
                    retry_after_ms = retry_delay.as_millis(),
                    "Machine broker unavailable; Cowboy queues runtime commands"
                );
                tokio::time::sleep(retry_delay).await;
                continue;
            }
        };
        let connected_at = tokio::time::Instant::now();
        shared.protocol.store(protocol, Ordering::Release);
        shared.account_stop_epoch.fetch_add(1, Ordering::AcqRel);
        notice_recovery::set_connected_if_active(&shared);
        shared.sent.lock().clear();
        shared.sent_ensure_versions.lock().clear();
        shared.accepted_reset_ensure_versions.lock().clear();
        paused_output::connected_anew(&shared);
        if let Err(error) =
            Box::pin(connected(&shared, reader, writer, buffered, &mut notify_rx)).await
        {
            tracing::warn!(error = %error, "Machine broker connection dropped");
        }
        shared.inventory_seen.store(false, Ordering::Release);
        shared.pending_worker_events.lock().clear();
        shared.withheld_events.lock().clear();
        shared.stored_acks.lock().clear();
        shared.pending_inventory.lock().clear();
        shared.interrupted_reloads.disconnected();
        notice_recovery::set_connected(&shared, false);
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        let retry_delay = broker_retry_delay(
            &mut backoff,
            connected_at.elapsed() >= BROKER_CONNECTION_STABLE_AFTER,
        );
        tracing::warn!(
            retry_after_ms = retry_delay.as_millis(),
            "Matrix will reconnect to the Machine broker"
        );
        tokio::time::sleep(retry_delay).await;
    }
}

async fn connected(
    shared: &Arc<Shared>,
    reader: FrameReader<OwnedReadHalf>,
    mut writer: OwnedWriteHalf,
    buffered: Vec<Frame>,
    notify_rx: &mut mpsc::UnboundedReceiver<()>,
) -> Result<()> {
    let pump = &shared.pump_observation;
    let mut ingress = pump_observation::Ingress::start(reader, pump);
    pump_observation::observe_phase!(
        pump,
        "generation_write",
        write_broker_frame(
            &mut writer,
            &Frame::CoreCommand {
                command: CoreCommand::SetDesiredGeneration {
                    generation: shared.desired_generation.clone(),
                    worker_command: shared.desired_worker_command.clone(),
                },
            },
        )
    )?;
    pump_observation::observe_phase!(
        pump,
        "send_declarations",
        send_declarations(shared, &mut writer)
    )?;
    inventory::process_buffered(shared, &mut writer, buffered).await?;
    if shared.shutdown.load(Ordering::Acquire) {
        return Ok(());
    }
    pump_observation::observe_phase!(pump, "send_pending", send_pending(shared, &mut writer))?;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
    let mut btw = btw::Attached::new(shared);
    let mut handoffs = handoff::Attached::new(shared);
    let mut reload_waits = interrupted_reload::Waits::default();
    let mut last_broker_frame = tokio::time::Instant::now();
    loop {
        tokio::select! {
            incoming = ingress.next() => {
                let frame = incoming?;
                // A stopping Controller can no longer persist what it consumes;
                // leaving the frame unacknowledged lets the worker replay it.
                if shared.shutdown.load(Ordering::Acquire) {
                    return Ok(());
                }
                last_broker_frame = tokio::time::Instant::now();
                pump_observation::observe_phase!(pump, "drain_ready_ingress", inventory::drain_ready_ingress(shared, &mut writer))?;
                pump_observation::observe_phase!(pump, pump_observation::frame_phase(&frame), handle_frame(shared, frame, &mut writer))?;
            }
            Some(command) = btw.next() => {
                // What was withheld may refuse the account.
                pump_observation::observe_phase!(pump, "drain_ready_ingress", inventory::drain_ready_ingress(shared, &mut writer))?;
                if !shared.shutdown.load(Ordering::Acquire)
                    && let Some(command) = btw::admit(shared, command)
                {
                    write_broker_frame(&mut writer, &Frame::CoreCommand { command }).await?;
                }
            }
            Some(taken) = handoffs.next() => {
                pump_observation::observe_phase!(pump, "drain_ready_ingress", inventory::drain_ready_ingress(shared, &mut writer))?;
                handoff::write(shared, &mut writer, taken).await?;
            }
            notified = notify_rx.recv() => {
                if shared.shutdown.load(Ordering::Acquire) {
                    return Ok(());
                }
                if notified.is_none() {
                    anyhow::bail!("runtime command channel closed");
                }
                pump_observation::observe_phase!(pump, "drain_ready_ingress", inventory::drain_ready_ingress(shared, &mut writer))?;
                pump_observation::observe_phase!(pump, "send_pending", send_pending(shared, &mut writer))?;
            }
            _ = heartbeat.tick() => {
                if !ingress.has_backlog() && last_broker_frame.elapsed() > Duration::from_secs(35) {
                    anyhow::bail!("Machine broker heartbeat timed out");
                }
                pump_observation::observe_phase!(pump, "drain_ready_ingress", inventory::drain_ready_ingress(shared, &mut writer))?;
                pump_observation::observe_phase!(pump, "send_pending", send_pending(shared, &mut writer))?;
                pump_observation::observe_phase!(pump, "heartbeat_write", write_broker_frame(&mut writer, &Frame::Heartbeat))?;
            }
        }
        // Only once everything the Machine said is read.
        if !ingress.has_backlog() {
            interrupted_reload::settle_when_asked(shared, &mut reload_waits);
        }
    }
}

/// R3-M11: mark `key` sent ONLY if `version` is still the current pending
/// entry; a newer reset staged during socket write must stay unsent and trigger
/// an immediate retry pass.
fn mark_sent(shared: &Shared, key: String, version: u64, command: &CoreCommand) {
    let still_current = {
        let pending = shared.pending.lock();
        let mut sent = shared.sent.lock();
        if pending.version(&key) == Some(version) {
            sent.insert(key);
            if let CoreCommand::EnsureSession { session } = command {
                shared
                    .sent_ensure_versions
                    .lock()
                    .insert(session.session_id.clone(), version);
            }
            true
        } else {
            false
        }
    };
    if !still_current {
        let _ = shared.notify.send(());
    }
}

async fn send_pending<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Arc<Shared>,
    writer: &mut W,
) -> Result<()> {
    highwaters::send_stored_acks(shared, writer).await?;
    paused_output::ask_again(shared, writer).await?;
    let mut commands: Vec<_> = {
        let pending = shared.pending.lock();
        pending
            .iter_with_versions()
            .map(|(key, version, command)| (key.clone(), version, command.clone()))
            .collect()
    };
    commands.sort_by_key(|(_, _, command)| command_priority(command));
    let mut deferred = HashSet::new();
    // Sessions whose launch or replacement waits for their account. Their
    // configuration belongs to the worker that is not there yet.
    let mut unlaunched = HashSet::new();
    for (key, version, command) in commands {
        let adopt_only_session = match &command {
            CoreCommand::EnsureSession { session } if session.adopt_only => {
                Some(session.session_id.clone())
            }
            _ => None,
        };
        if let Some(id) = command.session_id()
            && !inventory::command_admitted(shared, id)
        {
            deferred.insert(id.to_owned());
            continue;
        }
        if !can_send_pending_command(
            shared,
            writer,
            &key,
            version,
            &command,
            adopt_only_session.as_deref(),
            &mut deferred,
        )
        .await?
            || !account_admits(shared, &key, version, &command, &mut unlaunched).await?
        {
            continue;
        }
        let Some(mut command) =
            reset_admission::current(shared, &key, version, command, &mut deferred)
        else {
            continue;
        };
        if let CoreCommand::StopSession {
            session_id,
            command_id,
        } = &command
            && command_id.starts_with("reset-")
            && !reset_admission::reset_stop_paired_and_sent(shared, session_id, command_id)
        {
            continue;
        }
        if native_donor::maybe_stage_donor_reset_before_prompt(shared, &key, version, &command)
            .await
        {
            continue;
        }
        if !config_sync::prepare_or_park_prompt_for_send(shared, &key, version, &mut command) {
            continue;
        }
        notice_recovery::record_dispatch_worker_epoch_if_notice(shared, &command).await;
        let expected = Some((key.as_str(), version));
        let write = native_admission::send(shared, writer, expected, command.clone());
        match Box::pin(write).await? {
            native_admission::SendOutcome::Sent => {
                mark_sent(shared, key, version, &command);
            }
            native_admission::SendOutcome::Skipped => {
                if let Some(sid) = adopt_only_session {
                    deferred.insert(sid);
                }
            }
            native_admission::SendOutcome::Denied => {
                if let Some(sid) = adopt_only_session {
                    deferred.insert(sid);
                }
                reset_admission::denied(shared, key, version, &command).await?;
            }
        }
    }
    Ok(())
}

/// Keep a never attempted command of a held account pending, before anything
/// is prepared for it. Steering is settled instead: its message goes back to
/// the queue, and the turn it was meant for may end during the hold.
async fn account_admits(
    shared: &Arc<Shared>,
    key: &str,
    version: u64,
    command: &CoreCommand,
    unlaunched: &mut HashSet<String>,
) -> Result<bool> {
    if let CoreCommand::SetConfigOption { session_id, .. } = command {
        return Ok(!unlaunched.contains(session_id));
    }
    let Some(meta) = account_gate::subject(shared, command) else {
        return Ok(true);
    };
    if shared.attempted_sends.lock().contains(key)
        || (!account_gate::brakes(shared, &meta, command)
            && account_gate::admits(shared, &meta, command, false))
    {
        return Ok(true);
    }
    match command {
        CoreCommand::Steer { .. } => {
            let denied = reset_admission::denied(shared, key.to_owned(), version, command);
            Box::pin(denied).await?;
        }
        CoreCommand::Prompt { .. } => {}
        _ => {
            unlaunched.insert(meta.id);
        }
    }
    Ok(false)
}

async fn can_send_pending_command<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Arc<Shared>,
    writer: &mut W,
    key: &str,
    version: u64,
    command: &CoreCommand,
    adopt_only_session: Option<&str>,
    deferred: &mut HashSet<String>,
) -> Result<bool> {
    if shared.fenced_commands.lock().contains(key) {
        if let Some(sid) = adopt_only_session {
            deferred.insert(sid.to_owned());
        }
        return Ok(false);
    }
    if shared.sent.lock().contains(key) {
        return Ok(false);
    }
    if let Some(reason) = account_stop::pending_scope_error(shared, key, command)
        .or_else(|| command_unsupported_reason(shared, command))
    {
        if let Some(sid) = adopt_only_session {
            deferred.insert(sid.to_owned());
        }
        anyhow::ensure!(
            command.session_id().is_some(),
            "Machine runtime upgrade required for account-scoped Provider maintenance"
        );
        if let Some(session_id) = command.session_id() {
            if key == format!("ensure:{session_id}") {
                reset_admission::handle_ensure_command_ack(
                    shared,
                    session_id,
                    Some(version),
                    false,
                    Some(reason),
                )
                .await;
            } else {
                handle_frame(
                    shared,
                    Frame::CommandAck {
                        busy: None,
                        session_id: session_id.to_owned(),
                        command_id: key.to_owned(),
                        accepted: false,
                        reason: Some(reason.to_owned()),
                    },
                    writer,
                )
                .await?;
            }
        }
        return Ok(false);
    }
    if command
        .session_id()
        .is_some_and(|id| !shared.hub.accepts_runtime_projection(id))
        && !account_stop::delivered_without_projection(command)
    {
        if let Some(sid) = adopt_only_session {
            deferred.insert(sid.to_owned());
        }
        return Ok(false);
    }
    if let CoreCommand::Prompt {
        session_id,
        command_id,
        ..
    } = command
    {
        if prompt_tracking::is_prompt_commit_pending(shared, session_id, command_id) {
            return Ok(false);
        }
        let startups = shared.config_startups.lock();
        let recovery_fences = shared.recovery_fences.lock();
        if startups.contains(session_id)
            || recovery_fences.contains_key(session_id)
            || !shared.pending.lock().contains_key(key)
        {
            return Ok(false);
        }
    }
    if !shared.pending.lock().contains_key(key) {
        if let Some(sid) = adopt_only_session {
            deferred.insert(sid.to_owned());
        }
        return Ok(false);
    }
    Ok(true)
}

fn command_priority(command: &CoreCommand) -> (u8, u8, String) {
    match command {
        CoreCommand::RecoverExecutionSession { .. } => (1, 0, String::new()),
        CoreCommand::EnsureSession { .. } => (0, 0, String::new()),
        CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-") => {
            (1, 0, String::new())
        }
        CoreCommand::SetConfigOption { config_id, .. } => {
            let config_rank = match config_id.as_str() {
                // Changing the model can reset the provider's reasoning
                // choice, so replay it before reasoning_effort.
                "model" => 0,
                "reasoning_effort" => 1,
                _ => 2,
            };
            (2, config_rank, config_id.clone())
        }
        // Machine broker handles a reset stop synchronously. Prompts sent after it are
        // queued for the replacement worker instead of reaching the old worker
        // and being cleared by reset_session.
        _ => (3, 0, String::new()),
    }
}

async fn send_declarations<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
) -> Result<()> {
    let mut declarations: Vec<_> = shared.declarations.lock().values().cloned().collect();
    declarations.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    for mut session in declarations {
        if !shared.hub.accepts_runtime_projection(&session.session_id) {
            continue;
        }
        session.adopt_only = true;
        if let Some(reason) = command_unsupported_reason(
            shared,
            &CoreCommand::EnsureSession {
                session: session.clone(),
            },
        ) {
            shared
                .hub
                .broadcast_error(Some(session.session_id.clone()), reason.to_owned());
            continue;
        }
        let declared = session.clone();
        if native_admission::send(shared, writer, None, CoreCommand::EnsureSession { session })
            .await?
            != native_admission::SendOutcome::Sent
        {
            native_admission::declaration_denied(shared, &declared);
        }
    }
    Ok(())
}

fn acknowledge_pending_ensure_from_snapshot(shared: &Shared, worker: &WorkerSnapshot) {
    let key = format!("ensure:{}", worker.session_id);
    let removed = {
        let mut pending = shared.pending.lock();
        let Some(CoreCommand::EnsureSession { session }) = pending.get(&key) else {
            return;
        };
        if !snapshot_satisfies_ensure(worker, session) {
            return;
        }
        pending.remove(&key).is_some()
    };
    if removed {
        shared.sent.lock().remove(&key);
    }
}

/// A known session placed on a different runtime Machine than this connection,
/// or one that this Controller left out at its start. `meta.machine_id` is the
/// runtime Machine, also when execution is elsewhere.
fn foreign_session(shared: &Shared, session_id: &str) -> bool {
    let elsewhere = |machine| shared.hub.session_runs_elsewhere(session_id, machine);
    shared.hub.is_left_out(session_id) || shared.machine_id.as_deref().is_some_and(elsewhere)
}

fn reject_foreign_frame(shared: &Shared, session_id: &str, frame: &str) {
    tracing::warn!(
        machine = shared.machine_id.as_deref().unwrap_or_default(),
        session = %session_id,
        frame,
        "Machine frame names a session of another Machine, or one that is unavailable; dropped"
    );
}

use crate::subagent_transcripts::divert;

async fn apply_command_ack(
    shared: &Arc<Shared>,
    session_id: String,
    command_id: String,
    accepted: bool,
    reason: Option<String>,
    command: Option<CoreCommand>,
    parked_ambiguous: bool,
) {
    let reason = refused_start::explain(shared, &session_id, reason);
    snapshot::clear_departing_cleanup_on_ack(
        shared,
        &session_id,
        &command_id,
        accepted,
        command.as_ref(),
    );
    snapshot::handle_crashed_drain_command_ack(
        shared,
        &session_id,
        command.as_ref(),
        accepted,
        reason.as_deref(),
    );
    subagent_delivery::record_ack(
        shared,
        &session_id,
        &command_id,
        command.as_ref(),
        accepted,
        reason.as_deref(),
    )
    .await;
    if !accepted && matches!(&command, Some(CoreCommand::CancelSubagent { .. })) {
        shared.hub.broadcast_error(
            Some(session_id.clone()),
            reason
                .clone()
                .unwrap_or_else(|| "the subagent could not be stopped".to_owned()),
        );
    }
    if let Some(CoreCommand::Prompt {
        trace: Some(trace), ..
    }) = &command
        && let Some((_, telemetry)) = shared.telemetry.lock().as_ref()
    {
        telemetry.finish_delivery_trace(trace, accepted);
    }
    let reset_stop = matches!(&command, Some(CoreCommand::RecoverExecutionSession { .. }))
        || matches!(
            &command,
            Some(CoreCommand::StopSession { command_id, .. }) if command_id.starts_with("reset-")
        );
    if let Some(CoreCommand::StopSession { command_id, .. }) = &command
        && !command_id.starts_with("reset-")
    {
        shared.declarations.lock().remove(&session_id);
        shared.workers.lock().remove(&session_id);
    }
    let is_current_reset = reset_stop
        && match reset_admission::complete_current_reset_ack(
            shared,
            &session_id,
            &command_id,
            accepted,
            reason.as_deref(),
        )
        .await
        {
            reset_admission::ResetAckDisposition::Superseded => false,
            reset_admission::ResetAckDisposition::Handled => return,
            reset_admission::ResetAckDisposition::Completed => true,
        };
    protocol_gate::record_admission_refusal(
        shared,
        &session_id,
        command.as_ref(),
        accepted,
        reason.as_deref(),
    );
    if !accepted
        && matches!(&command, Some(CoreCommand::EnsureSession { .. }))
        && shared.optimistic_revivals.lock().remove(&session_id)
        && shared.hub.status(&session_id) == Some(Status::Starting)
    {
        let why = reason.clone().filter(|why| wait_reason::refused_start(why));
        shared.hub.set_status(&session_id, Status::Exited, why);
    }
    if accepted && matches!(&command, Some(CoreCommand::Prompt { .. })) {
        let of = crate::core::Of::Command(&command_id);
        let end = crate::core::ActorPromptEnd::Delivered;
        shared.hub.end_actor_prompt(&session_id, of, end);
    }
    if !accepted && !parked_ambiguous {
        notice_recovery::handle_rejected_ack(
            shared,
            &session_id,
            &command_id,
            command,
            is_current_reset,
            reason,
        );
    }
}

#[allow(clippy::too_many_lines)] // One exhaustive wire-frame dispatch keeps broker ordering visible.
async fn handle_frame<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Arc<Shared>,
    frame: Frame,
    writer: &mut W,
) -> Result<()> {
    let Some(frame) = inventory::defer_worker_event(shared, frame)? else {
        return Ok(());
    };
    match frame {
        Frame::BtwEvent {
            session_id,
            worker_epoch,
            request_id,
            conversation_id,
            event,
        } => btw::deliver(
            shared,
            &session_id,
            &worker_epoch,
            request_id,
            conversation_id,
            event,
        ),
        Frame::WorkerEvent {
            agent_no,
            session_id,
            worker_epoch,
            runtime_seq,
            event,
            diagnostics,
        } => {
            highwaters::handle_worker_event(
                shared,
                session_id,
                agent_no,
                worker_epoch,
                runtime_seq,
                event,
                diagnostics,
                writer,
            )
            .await?;
        }
        Frame::CommandAck {
            session_id,
            command_id,
            accepted,
            reason,
            busy,
        } => {
            if shared
                .btw
                .ack(&shared.hub, &session_id, &command_id, accepted)
            {
                return Ok(());
            }
            if (shared.handoff).ack(&session_id, &command_id, accepted, reason.as_deref()) {
                return Ok(());
            }
            let reason = if !accepted
                && busy.is_some()
                && shared.machine_protocol
                    >= crate::machine_protocol::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION
            {
                Some("account_busy".to_owned())
            } else {
                reason
            };
            if foreign_session(shared, &session_id) {
                reject_foreign_frame(shared, &session_id, "CommandAck");
                return Ok(());
            }
            if command_id == format!("ensure:{session_id}") {
                Box::pin(reset_admission::handle_ensure_command_ack(
                    shared,
                    &session_id,
                    None,
                    accepted,
                    reason.as_deref(),
                ))
                .await;
                return Ok(());
            }
            worker_end::note_stop_answer(shared, &session_id, &command_id, accepted);
            let Some((command, parked_ambiguous)) = notice_recovery::take_acked_command(
                shared,
                &session_id,
                &command_id,
                accepted,
                reason.as_deref(),
            ) else {
                return Ok(());
            };
            if account_stop::acknowledge(
                shared,
                &command_id,
                command.as_ref(),
                accepted,
                reason.as_deref(),
            ) {
                return Ok(());
            }
            apply_command_ack(
                shared,
                session_id,
                command_id,
                accepted,
                reason,
                command,
                parked_ambiguous,
            )
            .await;
        }
        Frame::Snapshot { worker } => {
            if foreign_session(shared, &worker.session_id) {
                reject_foreign_frame(shared, &worker.session_id, "worker snapshot");
                return Ok(());
            }
            if inventory::defer_or_skip_snapshot(
                shared,
                &worker,
                shared.protocol.load(Ordering::Acquire),
                false,
            ) {
                return Ok(());
            }
            inventory::project_standalone_snapshot(shared, &worker).await?;
        }
        Frame::ProviderCustodyRemoved {
            session_id,
            agent_no,
            provider,
            account,
        } => {
            custody::retire_custody_session(shared, &session_id, agent_no, &provider, &account)
                .await;
        }
        Frame::CrashedWorkerDrained {
            agent_no,
            session_id,
            worker_epoch,
        } => {
            let _projection = shared.hub.runtime_projection_guard();
            if shared.hub.matches_runtime_agent(&session_id, agent_no) {
                snapshot::handle_crashed_worker_drained_frame(shared, &session_id, &worker_epoch);
            }
        }
        Frame::Welcome {
            workers, protocol, ..
        } => {
            shared.protocol.store(protocol, Ordering::Release);
            update_worker_snapshots(shared, workers, protocol).await;
        }
        Frame::Heartbeat => {}
        Frame::Reject { reason } => anyhow::bail!("Machine broker rejected controller: {reason}"),
        other => tracing::debug!(?other, "ignoring unrelated Machine broker frame"),
    }
    Ok(())
}

async fn adopt_snapshot(shared: &Arc<Shared>, worker: &WorkerSnapshot) {
    if !shared
        .hub
        .matches_runtime_agent(&worker.session_id, worker.agent_no)
    {
        return;
    }
    let gate = shared.hub.agent_advance_gate(&worker.session_id);
    let _agent = gate.lock().await;
    if !shared
        .hub
        .matches_runtime_agent(&worker.session_id, worker.agent_no)
    {
        return;
    }
    if let Err(error) = shared
        .hub
        .ensure_resident(&worker.session_id, "worker_snapshot")
        .await
    {
        tracing::warn!(%error, "worker adoption hydration failed");
        return;
    }
    let mut projected = false;
    native_admission::snapshot(shared, worker, || {
        projected = project_snapshot(shared, worker);
    })
    .await;
    if projected {
        let installed = shared.workers.lock().get(&worker.session_id).cloned();
        if let Some(installed) = installed {
            notice_recovery::retire_superseded_prompts_for_snapshot(shared, &installed);
        }
    }
}

// Only workers advertising draining delivery accept commands throughout rollout drain.
fn live_delivery_owner(worker: &WorkerSnapshot) -> bool {
    worker.has_connected_owner()
        && worker.draining_current_turn_supported()
        && !worker.crashed_drain_active
        && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
}

fn worker_status(state: WorkerState) -> Status {
    match state {
        WorkerState::Starting => Status::Starting,
        WorkerState::Running | WorkerState::Draining => Status::Running,
        WorkerState::Busy => Status::Busy,
        WorkerState::Exited => Status::Exited,
        WorkerState::Crashed => Status::Crashed,
    }
}

fn recoverable_live_worker_error(
    hub: &Hub,
    session_id: &str,
    state: WorkerState,
    detail: Option<&str>,
) -> bool {
    matches!(state, WorkerState::Running | WorkerState::Draining)
        && hub.session_info(session_id).is_some_and(|session| {
            detail.is_some_and(|detail| {
                let behavior =
                    session.meta.provider_behavior.clone().unwrap_or_else(|| {
                        crate::provider::legacy_behavior(&session.meta.provider)
                    });
                detail == crate::core::MODEL_REFUSAL_DETAIL
                    || crate::provider::keeps_worker_alive_for_behavior(&behavior, detail)
            })
        })
}

fn pending_prompt_for(shared: &Shared, session_id: &str) -> bool {
    shared.pending.lock().values().any(|command| {
        matches!(
            command,
            CoreCommand::Prompt {
                session_id: pending_session,
                ..
            } if pending_session == session_id
        )
    })
}

// A snapshot may already include a replayed retirement event. Only apply
// the decrement when that event advances the snapshot's runtime watermark.
fn retire_snapshot_prompt(count: u64, watermark: u64, seq: u64, event: &RuntimeEvent) -> u64 {
    if seq > watermark
        && matches!(
            event,
            RuntimeEvent::TurnStarted { .. } | RuntimeEvent::UndeliveredPrompt { .. }
        )
    {
        count.saturating_sub(1)
    } else {
        count
    }
}

fn idle_snapshot_guard(shared: &Shared, worker: &WorkerSnapshot) -> Option<u64> {
    let idle = worker.current_turn_id.is_none()
        && worker.pending_prompt_count == 0
        && matches!(worker.state, WorkerState::Running | WorkerState::Draining);
    if idle && !pending_prompt_for(shared, &worker.session_id) {
        shared.hub.in_flight_prompt_epoch(&worker.session_id)
    } else {
        None
    }
}

fn reconcile_idle_guard(shared: &Shared, session_id: &str, guard_epoch: Option<u64>) {
    if let Some(guard_epoch) = guard_epoch {
        shared.hub.reconcile_runtime_idle(session_id, guard_epoch);
    }
}

fn apply_worker_status(hub: &Hub, session_id: &str, state: WorkerState, detail: Option<String>) {
    // The idle edge after a typed refusal describes the still-live worker, not
    // another completion. Preserve both the hold and any newer explicit send's
    // dispatch guard instead of re-emitting a terminal status that clears it.
    // Draining may carry a generation-handoff explanation; it is maintenance,
    // not a successful turn or a new provider failure. Claude's native session
    // can still report `running` after the refused prompt returns, so the
    // worker emits Busy -> Running without a new turn. Only TurnStarted begins
    // an explicit next turn and releases the hold.
    if (state == WorkerState::Draining
        || (matches!(state, WorkerState::Running | WorkerState::Busy)
            && detail
                .as_deref()
                .is_none_or(|detail| detail == crate::core::MODEL_REFUSAL_DETAIL)))
        && hub.latest_crash_detail(session_id).as_deref() == Some(crate::core::MODEL_REFUSAL_DETAIL)
    {
        return;
    }
    // Recoverable turn failures keep the native worker alive, but hold the
    // Controller queue. Supervisor reuses it for the next explicit prompt.
    let live_recoverable = recoverable_live_worker_error(hub, session_id, state, detail.as_deref());
    let status = if live_recoverable {
        Status::Crashed
    } else {
        worker_status(state)
    };
    hub.project_streamed_runtime_status(session_id, status, detail);
    if live_recoverable {
        hub.set_recoverable_live_worker(session_id, true);
    }
}

#[allow(clippy::too_many_lines)] // Keep the exhaustive lifecycle projection behind one binding fence.
fn apply_event(hub: &Hub, session_id: &str, event: RuntimeEvent) {
    if !hub.accepts_runtime_projection(session_id) {
        return;
    }
    match event {
        RuntimeEvent::Ready { agent_session_id } => {
            if let Some(agent_session_id) = agent_session_id {
                hub.set_agent_session_id(session_id, agent_session_id);
            }
            apply_worker_status(hub, session_id, WorkerState::Running, None);
        }
        RuntimeEvent::Status { state, detail } => {
            apply_worker_status(hub, session_id, state, detail);
        }
        // Capability metadata is projected by highwaters using the owning
        // worker's snapshot; the raw event alone cannot authorize delivery.
        RuntimeEvent::Update { update, .. }
            if crate::runtime_wire::current_turn_support(&update).is_some() => {}
        RuntimeEvent::Update { update, .. }
            if crate::runtime_wire::background_tasks_count(&update).is_some() =>
        {
            // Session metadata, never a transcript row.
            if let Some(count) = crate::runtime_wire::background_tasks_count(&update) {
                hub.observe_worker_background_level(
                    session_id,
                    count,
                    crate::runtime_wire::worker_pins_count(&update),
                );
            }
        }
        RuntimeEvent::Update { update, .. }
            if update["sessionUpdate"]
                == crate::runtime_wire::worker_task::WORKER_TASK_REPORT_UPDATE => {}
        RuntimeEvent::Update { update, .. } if cache_events::is_observation(&update) => {}
        RuntimeEvent::Update { update, cmid } => {
            if update
                .get("sessionUpdate")
                .and_then(serde_json::Value::as_str)
                == Some(crate::runtime_wire::STEERING_RESULT_UPDATE)
            {
                return; // Consumed by the delivery waiter, not conversation content.
            }
            if crate::runtime_wire::native_cycle(&update).is_some()
                || crate::runtime_wire::uncertain_effect(&update).is_some()
            {
                return; // Worker metadata, never a transcript row.
            }
            let compact_failure = remote_compact_failure(hub, session_id, &update);
            hub.push_tagged_from_worker(session_id, Event::Update { update }, cmid);
            if let Some(message) = compact_failure {
                hub.record_session_error(session_id, &message);
            }
        }
        RuntimeEvent::ConfigOptions { options } => hub.set_config_options(session_id, options),
        RuntimeEvent::ContextUsage {
            used,
            size,
            raw,
            observed_at_ms,
        } => hub.set_session_usage(
            session_id,
            crate::agent_model::SessionUsage {
                used,
                size,
                raw,
                observed_at_ms,
                compacted_at_ms: None,
            },
        ),
        RuntimeEvent::PermissionRequest {
            request_id,
            tool_call,
            options,
        } => hub.push(
            session_id,
            Event::PermissionRequest {
                request_id,
                tool_call,
                options,
            },
        ),
        RuntimeEvent::PermissionResolved {
            request_id,
            option_id,
        } => hub.push(
            session_id,
            Event::PermissionResolved {
                request_id,
                option_id,
            },
        ),
        RuntimeEvent::TurnStarted { turn_id, .. } => {
            hub.set_status(session_id, Status::Busy, None);
            hub.note_turn_started(session_id, &turn_id);
        }
        RuntimeEvent::TurnEnded {
            turn_id,
            stop_reason,
            usage,
        } => project_turn_ended(hub, session_id, &turn_id, &stop_reason, usage),
        RuntimeEvent::AgentSessionId {
            agent_session_id, ..
        } => {
            hub.set_agent_session_id(session_id, agent_session_id);
        }
        // `wakeups::apply` takes it, which also knows where it was asked.
        RuntimeEvent::ScheduleWakeup { .. } => {}
        RuntimeEvent::UndeliveredPrompt {
            command_id,
            cmid,
            content,
            error,
        } => {
            prompt_tracking::handle_undelivered_from_hub_or_unverified(
                hub,
                session_id,
                &command_id,
                cmid.as_deref(),
                content,
                error,
            );
        }
        RuntimeEvent::CommandRejected { message, .. } | RuntimeEvent::Error { message } => {
            hub.broadcast_error(Some(session_id.to_owned()), message);
        }
    }
}

use prompt_tracking::{handle_rejected_command_with_provenance, project_turn_ended};

#[cfg(test)]
use native_donor::projected_provider_auth_failure;

fn mark_projected_provider_auth_expired(shared: &Shared, session_id: &str, event: &RuntimeEvent) {
    native_donor::mark_projected_provider_auth_expired(shared, session_id, event);
}

const REMOTE_COMPACT_FAILURE_PREFIX: &str = "Error running remote compact task:";

/// A failed context compaction is a session error. Agents that received the
/// `session.compaction` client capability report it as a typed
/// `compaction_update`. Older Codex ACP releases instead report a failed remote
/// `/compact` as an ordinary assistant message rather than a runtime error;
/// promote only that documented compact sequence, so arbitrary assistant text
/// containing "Error" remains conversation content and creates no incident.
fn remote_compact_failure(
    hub: &Hub,
    session_id: &str,
    update: &serde_json::Value,
) -> Option<String> {
    match update
        .get("sessionUpdate")
        .and_then(serde_json::Value::as_str)
    {
        Some("compaction_update") => return typed_compaction_failure(update),
        Some("agent_message_chunk") => {}
        _ => return None,
    }
    let message = update
        .pointer("/content/text")
        .and_then(serde_json::Value::as_str)?;
    if !message.starts_with(REMOTE_COMPACT_FAILURE_PREFIX) {
        return None;
    }

    let (events, _) = hub.snapshot(session_id)?;
    let active_compaction = events
        .iter()
        .rev()
        .take(16)
        .find_map(|envelope| match &envelope.event {
            Event::Update { update }
                if update
                    .get("sessionUpdate")
                    .and_then(serde_json::Value::as_str)
                    == Some("tool_call")
                    && update
                        .pointer("/_meta/contextCompaction")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true) =>
            {
                Some(
                    update.get("status").and_then(serde_json::Value::as_str) == Some("in_progress"),
                )
            }
            Event::TurnEnd { .. } => Some(false),
            _ => None,
        })
        .unwrap_or(false);

    active_compaction.then(|| message.trim_end().to_owned())
}

fn typed_compaction_failure(update: &serde_json::Value) -> Option<String> {
    if update.get("status").and_then(serde_json::Value::as_str) != Some("failed") {
        return None;
    }
    let detail = update
        .get("error")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|error| !error.is_empty());
    Some(detail.map_or_else(
        || "Context compaction failed".to_owned(),
        |error| format!("Context compaction failed: {error}"),
    ))
}

#[cfg(test)]
fn handle_rejected_command(
    hub: &Hub,
    session_id: &str,
    command: Option<CoreCommand>,
    reason: Option<String>,
) {
    handle_rejected_command_with_provenance(hub, session_id, command, reason, None);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // T6: the Controller names the worker incarnation of every subagent
    // snapshot it ingests, and observes incarnation changes per session.
    #[test]
    fn t6_subagent_snapshots_carry_their_worker_incarnation() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "claude-code".into(),
            "/tmp".into(),
            "t".into(),
            crate::model::SessionOrigin::Api,
            false,
        );
        let snapshot = RuntimeEvent::Update {
            update: serde_json::json!({
                "sessionUpdate": crate::runtime_wire::SUBAGENT_UPDATE,
                "sessionId": "child", "revision": 1, "state": "running",
            }),
            cmid: None,
        };
        let changes = crate::transcript_anchors::METRICS
            .epoch_changes
            .load(Ordering::Relaxed);
        let RuntimeEvent::Update { update, .. } =
            crate::subagent_transcripts::stamp_worker_incarnation(
                &hub,
                "s",
                "worker-1",
                snapshot.clone(),
            )
        else {
            panic!("an update stays an update");
        };
        assert_eq!(update["incarnation"], "worker-1");
        let RuntimeEvent::Update { update, .. } =
            crate::subagent_transcripts::stamp_worker_incarnation(&hub, "s", "worker-2", snapshot)
        else {
            panic!("an update stays an update");
        };
        assert_eq!(update["incarnation"], "worker-2");
        assert_eq!(
            hub.subagent_observations("s")
                .unwrap()
                .incarnation
                .as_deref(),
            Some("worker-2")
        );
        assert!(
            crate::transcript_anchors::METRICS
                .epoch_changes
                .load(Ordering::Relaxed)
                > changes
        );
        let other = RuntimeEvent::Update {
            update: serde_json::json!({"sessionUpdate": "agent_message_chunk"}),
            cmid: None,
        };
        let RuntimeEvent::Update { update, .. } =
            crate::subagent_transcripts::stamp_worker_incarnation(&hub, "s", "worker-2", other)
        else {
            panic!("an update stays an update");
        };
        assert!(
            update.get("incarnation").is_none(),
            "only subagent snapshots are stamped"
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)] // One restored binding exercises every adoption/replay boundary.
    async fn execution_environment_restore_rejects_events_and_worker_adoption() {
        for binding in [
            crate::execution_environment::fixture(),
            crate::execution_environment::ExecutionBinding::from_record(serde_json::json!({
                "schema": 99, "retained": "future"
            })),
            crate::execution_environment::ExecutionBinding::from_record(serde_json::Value::Null),
        ] {
            let hub = Hub::new();
            hub.create_session(crate::core::SessionRegistration {
                id: "s".into(),
                provider: "codex".into(),
                provider_version: "1.0.0".into(),
                provider_generation_digest: "sha256:original".into(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: Some(7),
                provider_behavior: None,
                machine_id: "ovh".into(),
                workspace_id: None,
                workspace_name: None,
                workspace_source_path: None,
                execution_binding: Some(binding.clone()),
                cwd: "/runtime/session".into(),
                title: "test".into(),
                origin: crate::model::SessionOrigin::Web,
                system: false,
                owner_user_id: None,
                owner_username: None,
            });
            hub.set_agent_session_id("s", "original-native".into());
            hub.set_config_options(
                "s",
                serde_json::json!([{ "id": "model", "currentValue": "original" }]),
            );
            let before = serde_json::to_value(hub.session_info("s").unwrap()).unwrap();
            let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
            let mut worker = snapshot("s");
            worker.agent_session_id = Some("different-native".into());
            worker.config_options =
                Some(serde_json::json!([{ "id": "model", "currentValue": "different" }]));
            assert!(!apply_snapshot(&runtime.shared, &worker));
            update_worker_snapshots(&runtime.shared, vec![worker.clone()], PROTOCOL_VERSION).await;
            assert!(runtime.shared.declarations.lock().is_empty());
            reset_after_workspace_replacement(&runtime.shared, "s");
            assert!(runtime.pending_for_test().is_empty());
            for event in [
                RuntimeEvent::Ready {
                    agent_session_id: Some("different-native".into()),
                },
                RuntimeEvent::ConfigOptions {
                    options: serde_json::json!([]),
                },
                RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
            ] {
                apply_event(&hub, "s", event);
            }
            assert_eq!(
                serde_json::to_value(hub.session_info("s").unwrap()).unwrap(),
                before
            );
            assert_eq!(
                hub.session_info("s").unwrap().meta.execution_binding,
                Some(binding)
            );

            // Even an already-retained legacy launch cannot cross a reconnect
            // as a local Ensure/config/prompt. Explicit Stop/Cancel remain usable.
            let launch = worker.launch.unwrap();
            runtime
                .shared
                .declarations
                .lock()
                .insert("s".into(), launch.clone());
            runtime.queue(
                "ensure:s".into(),
                CoreCommand::EnsureSession { session: launch },
            );
            runtime.set_config_option("s", "model", serde_json::json!("different"));
            runtime.prompt("s", vec![], None);
            let mut bytes = Vec::new();
            send_declarations(&runtime.shared, &mut bytes)
                .await
                .unwrap();
            assert!(bytes.is_empty());
            assert!(pending_wire_commands(&runtime).await.is_empty());
            runtime.cancel("s");
            runtime.stop("s");
            let stop_commands = pending_wire_commands(&runtime).await;
            assert_eq!(stop_commands.len(), 2);
            assert!(stop_commands.iter().all(|command| matches!(
                command,
                CoreCommand::Cancel { .. } | CoreCommand::StopSession { .. }
            )));
        }
    }

    #[tokio::test]
    async fn background_task_level_is_session_metadata_restored_from_snapshots() {
        let hub = Hub::new();
        hub.pin_test_runtime("claude-code=local");
        hub.create_local_session(
            "s".to_owned(),
            "claude-code".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_status("s", Status::Running, None);
        let background = |hub: &Hub| hub.session_info("s").unwrap().meta.background_tasks;
        let before = hub.snapshot("s").unwrap().0.len();
        apply_event(
            &hub,
            "s",
            RuntimeEvent::Update {
                update: crate::runtime_wire::background_tasks_update(2),
                cmid: None,
            },
        );
        assert_eq!(background(&hub), 2);
        // Never a transcript row, and never a dispatch hold.
        assert_eq!(hub.snapshot("s").unwrap().0.len(), before);
        assert_eq!(hub.status("s"), Some(Status::Running));

        // A Controller restart forgets the level; the worker snapshot restores it.
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        hub.set_background_tasks("s", 0);
        let mut worker = snapshot("s");
        worker.launch.as_mut().unwrap().provider = "claude-code".to_owned();
        worker.state = WorkerState::Running;
        worker.current_turn_id = None;
        worker.background_tasks = Some(1);
        assert!(apply_snapshot(&runtime.shared, &worker));
        assert_eq!(background(&hub), 1);
        // A peer that predates the level leaves it untouched.
        worker.background_tasks = None;
        assert!(apply_snapshot(&runtime.shared, &worker));
        assert_eq!(background(&hub), 1);
        // Its worker's exit ends the background work it owned.
        worker.state = WorkerState::Exited;
        worker.background_tasks = Some(1);
        assert!(apply_snapshot(&runtime.shared, &worker));
        assert_eq!(background(&hub), 0);

        hub.set_background_tasks("s", 3);
        hub.set_status("s", Status::Starting, None);
        assert_eq!(background(&hub), 0);
    }

    #[tokio::test]
    async fn prompt_retirement_events_decrement_pending_count_once() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.adopt_worker_pending_prompt("s");
        let mut worker = snapshot("s");
        worker.pending_prompt_count = 2;
        worker.last_runtime_seq = 10;
        worker.reports_worker_pins = true;
        worker.background_tasks = Some(2);
        worker.worker_pinned_background_tasks = Some(0);
        let runtime = RemoteRuntime::for_test(hub, vec![worker]);
        let started = RuntimeEvent::TurnStarted {
            turn_id: "turn".into(),
            command_id: "first".into(),
        };
        update_snapshot_from_event(&runtime.shared, "s", 11, &started);
        update_snapshot_from_event(&runtime.shared, "s", 11, &started);
        assert_eq!(runtime.shared.workers.lock()["s"].pending_prompt_count, 1);
        let undelivered = RuntimeEvent::UndeliveredPrompt {
            command_id: "second".into(),
            cmid: None,
            content: vec![],
            error: "refused".into(),
        };
        update_snapshot_from_event(&runtime.shared, "s", 12, &undelivered);
        assert_eq!(runtime.shared.workers.lock()["s"].pending_prompt_count, 0);
        update_snapshot_from_event(
            &runtime.shared,
            "s",
            13,
            &RuntimeEvent::TurnEnded {
                turn_id: "turn".into(),
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        update_snapshot_from_event(
            &runtime.shared,
            "s",
            14,
            &RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: None,
            },
        );
        let idle = runtime.shared.workers.lock()["s"].clone();
        assert!(idle_snapshot_guard(&runtime.shared, &idle).is_some());
        assert_eq!(
            runtime.delivery_diagnostics("s")["worker"]["pending_prompt_count"],
            0
        );
        let diagnostics = runtime.delivery_diagnostics("s");
        let worker = &diagnostics["worker"];
        assert_eq!(worker["reports_worker_pins"], true);
        assert_eq!(worker["background_tasks"], 2);
        assert_eq!(worker["worker_pinned_background_tasks"], 0);
        assert_eq!(worker["has_worker_pins"], false);
    }

    #[tokio::test]
    async fn a_named_native_cycle_is_steerable_but_never_cancelled_or_stored() {
        let hub = Hub::new();
        hub.create_local_session(
            "cycle".to_owned(),
            "claude-code".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let mut worker = snapshot("cycle");
        worker.supports_current_turn = true;
        worker.current_turn_id = None;
        worker.delivery_controls.version = 1;
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        runtime
            .shared
            .workers
            .lock()
            .insert("cycle".into(), worker.clone());
        runtime.connect_for_test();
        assert_eq!(runtime.delivery_target("cycle"), None);

        let named = RuntimeEvent::Update {
            update: crate::runtime_wire::native_cycle_update(Some("native-a")),
            cmid: None,
        };
        let before = hub.snapshot("cycle").unwrap().0.len();
        update_snapshot_from_event(&runtime.shared, "cycle", 5, &named);
        apply_event(&hub, "cycle", named);
        assert_eq!(
            hub.snapshot("cycle").unwrap().0.len(),
            before,
            "never a transcript row"
        );
        let target = runtime.delivery_target("cycle").unwrap();
        assert_eq!(target.turn_id, "native-a");
        assert_eq!(target.worker_epoch, worker.worker_epoch);
        assert!(
            runtime
                .start_cancel_turn("cycle", &target, "stop".into())
                .is_err()
        );
        let effect = runtime
            .start_steer_targeted("cycle", vec![], "join".into(), Some(&target), false)
            .unwrap();
        assert!(matches!(
            runtime.pending_for_test().as_slice(),
            [CoreCommand::Steer { turn_id, .. }] if turn_id == "native-a"
        ));
        drop(effect);

        // A Cowboy turn takes precedence and clears the name.
        update_snapshot_from_event(
            &runtime.shared,
            "cycle",
            6,
            &RuntimeEvent::TurnStarted {
                turn_id: "turn-1".into(),
                command_id: "command-1".into(),
            },
        );
        assert_eq!(runtime.delivery_target("cycle").unwrap().turn_id, "turn-1");
        update_snapshot_from_event(
            &runtime.shared,
            "cycle",
            7,
            &RuntimeEvent::TurnEnded {
                turn_id: "turn-1".into(),
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        assert_eq!(runtime.delivery_target("cycle"), None);
        for cycle in [Some("native-b"), None] {
            update_snapshot_from_event(
                &runtime.shared,
                "cycle",
                8,
                &RuntimeEvent::Update {
                    update: crate::runtime_wire::native_cycle_update(cycle),
                    cmid: None,
                },
            );
        }
        assert_eq!(runtime.delivery_target("cycle"), None);
    }

    #[tokio::test]
    async fn current_turn_requires_live_capability_and_retains_exact_fences() {
        let hub = Hub::new();
        let mut worker = snapshot("steering");
        worker.supports_current_turn = false;
        let runtime = RemoteRuntime::for_test(hub, vec![worker.clone()]);
        runtime.connect_for_test();
        assert!(
            runtime
                .start_steer("steering", vec![], "one".into())
                .is_err()
        );
        worker.supports_current_turn = true;
        worker.current_turn_id = Some("original-turn".into());
        runtime
            .shared
            .workers
            .lock()
            .insert("steering".into(), worker.clone());
        let original = runtime.delivery_target("steering").unwrap();
        for target in [
            crate::send_delivery::DeliveryTarget {
                worker_epoch: "replaced-worker".into(),
                ..original.clone()
            },
            crate::send_delivery::DeliveryTarget {
                turn_id: "expired-turn".into(),
                ..original.clone()
            },
        ] {
            assert!(
                runtime
                    .start_steer_targeted("steering", vec![], "stale".into(), Some(&target), false,)
                    .is_err()
            );
            assert!(runtime.pending_for_test().is_empty());
            assert!(runtime.shared.steering.lock().is_empty());
        }
        let effect = runtime
            .start_steer_targeted(
                "steering",
                vec![serde_json::json!({"type":"text","text":"correction"})],
                "one".into(),
                Some(&original),
                false,
            )
            .unwrap();
        assert!(runtime.pending_for_test().iter().any(|command| matches!(command,
            CoreCommand::Steer { worker_epoch, turn_id, cmid, .. }
            if *worker_epoch == worker.worker_epoch && turn_id == "original-turn" && cmid == "one")));
        assert!(
            runtime
                .start_steer("steering", vec![], "two".into())
                .is_err()
        );
        assert_eq!(
            runtime.delivery_diagnostics("steering")["pending_current_turn"],
            serde_json::json!(["one"])
        );
        drop(effect);
        assert_eq!(
            runtime.delivery_diagnostics("steering")["pending_current_turn"],
            serde_json::json!([])
        );
        assert!(
            !runtime
                .pending_for_test()
                .iter()
                .any(|command| matches!(command, CoreCommand::Steer { .. }))
        );
        assert!(runtime.shared.steering.lock().is_empty());
        runtime
            .shared
            .workers
            .lock()
            .get_mut("steering")
            .unwrap()
            .current_turn_id = None;
        assert!(
            runtime
                .start_steer("steering", vec![], "three".into())
                .is_err()
        );
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_delivery_and_settlement() {
        use crate::send_delivery::DeliveryTarget;

        let mut worker = snapshot("s");
        worker.drain_requested = true;
        worker.supports_current_turn = true;
        worker.delivery_controls.version =
            crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION;
        worker.background_tasks = Some(1);
        let target = DeliveryTarget {
            worker_epoch: worker.worker_epoch.clone(),
            turn_id: "turn-1".into(),
        };
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![worker]);
        assert_eq!(runtime.delivery_target("s"), None);
        runtime.connect_for_test();
        assert_eq!(runtime.delivery_target("s"), Some(target.clone()));
        assert_eq!(runtime.delivery_turn_finished("s", &target), Ok(false));
        for stale in [
            DeliveryTarget {
                worker_epoch: "other-epoch".into(),
                ..target.clone()
            },
            DeliveryTarget {
                turn_id: "other-turn".into(),
                ..target.clone()
            },
        ] {
            assert!(
                runtime
                    .start_steer_targeted("s", vec![], "stale".into(), Some(&stale), false)
                    .is_err()
            );
            assert!(
                runtime
                    .start_cancel_turn("s", &stale, "stale".into())
                    .is_err()
            );
            assert!(runtime.delivery_turn_finished("s", &stale).is_err());
        }
        assert!(
            runtime
                .start_steer_targeted("s", vec![], "checkpoint".into(), Some(&target), true)
                .is_err()
        );
        assert!(runtime.pending_for_test().is_empty());

        let steer = runtime
            .start_steer_targeted("s", vec![], "steer".into(), Some(&target), false)
            .unwrap();
        assert!(matches!(
            runtime.pending_for_test().as_slice(),
            [CoreCommand::Steer { worker_epoch, turn_id, .. }]
                if *worker_epoch == target.worker_epoch && *turn_id == target.turn_id
        ));
        assert!(
            runtime
                .start_cancel_turn("s", &target, "cancel".into())
                .is_err()
        );
        drop(steer);
        let cancel = runtime
            .start_cancel_turn("s", &target, "cancel".into())
            .unwrap();
        assert!(matches!(
            runtime.pending_for_test().as_slice(),
            [CoreCommand::CancelTurn { target: actual, .. }] if actual == &target
        ));
        drop(cancel);

        update_snapshot_from_event(
            &runtime.shared,
            "s",
            5,
            &RuntimeEvent::TurnEnded {
                turn_id: target.turn_id.clone(),
                stop_reason: "cancelled".into(),
                usage: None,
            },
        );
        assert_eq!(runtime.delivery_turn_finished("s", &target), Ok(false));
        for state in [WorkerState::Running, WorkerState::Draining] {
            update_snapshot_from_event(
                &runtime.shared,
                "s",
                6,
                &RuntimeEvent::Status {
                    state,
                    detail: None,
                },
            );
            assert_eq!(runtime.delivery_turn_finished("s", &target), Ok(true));
            assert_eq!(runtime.delivery_target("s"), None);
            assert!(runtime.start_steer("s", vec![], "idle".into()).is_err());
            assert!(
                runtime
                    .start_cancel_turn("s", &target, "idle".into())
                    .is_err()
            );
        }
        assert!(runtime.pending_for_test().is_empty());
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_legacy_gate_preserves_interrupt_settlement() {
        for version in [0, 1, 2] {
            let mut worker = snapshot("s");
            worker.supports_current_turn = true;
            worker.delivery_controls.version = version;
            worker.delivery_controls.next_checkpoint = true;
            let runtime = RemoteRuntime::for_test(Hub::new(), vec![worker.clone()]);
            runtime.connect_for_test();
            let target = runtime.delivery_target("s").unwrap();
            if version > 0 {
                let steer = runtime
                    .start_steer_targeted("s", vec![], "steer".into(), Some(&target), true)
                    .unwrap();
                drop(steer);
                let cancel = runtime
                    .start_cancel_turn("s", &target, "cancel".into())
                    .unwrap();
                drop(cancel);
            }

            // Deliberately keep the raw advertised flags true: even before
            // Hub sanitization, the admission boundary must honor the version.
            worker.drain_requested = true;
            runtime.shared.workers.lock().insert("s".into(), worker);
            let allowed = version >= 2;
            assert_eq!(
                runtime.delivery_target("s"),
                allowed.then(|| target.clone())
            );
            let controls = runtime.delivery_controls("s");
            assert_eq!(controls.version, version);
            assert_eq!(controls.next_checkpoint, allowed);
            for next_checkpoint in [false, true] {
                let steer = runtime.start_steer_targeted(
                    "s",
                    vec![],
                    "draining".into(),
                    Some(&target),
                    next_checkpoint,
                );
                assert_eq!(steer.is_ok(), allowed);
                drop(steer);
            }
            let cancel = runtime.start_cancel_turn("s", &target, "draining-cancel".into());
            assert_eq!(cancel.is_ok(), allowed);
            drop(cancel);
            assert!(runtime.pending_for_test().is_empty());
            assert!(runtime.shared.steering.lock().is_empty());
            // A cancellation target captured before drain is still valid
            // settlement evidence, even if new delivery is now unavailable.
            assert_eq!(runtime.delivery_turn_finished("s", &target), Ok(false));
            update_snapshot_from_event(
                &runtime.shared,
                "s",
                5,
                &RuntimeEvent::TurnEnded {
                    turn_id: target.turn_id.clone(),
                    stop_reason: "cancelled".into(),
                    usage: None,
                },
            );
            assert_eq!(runtime.delivery_turn_finished("s", &target), Ok(false));
            for state in [WorkerState::Running, WorkerState::Draining] {
                update_snapshot_from_event(
                    &runtime.shared,
                    "s",
                    6,
                    &RuntimeEvent::Status {
                        state,
                        detail: None,
                    },
                );
                assert_eq!(runtime.delivery_turn_finished("s", &target), Ok(true));
                assert_eq!(runtime.delivery_target("s"), None);
                assert_eq!(runtime.delivery_controls("s").version, version);
            }
        }
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_native_cycle_and_terminal_fences() {
        let mut worker = snapshot("s");
        worker.drain_requested = true;
        worker.state = WorkerState::Draining;
        worker.supports_current_turn = true;
        worker.delivery_controls.version =
            crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION;
        worker.current_turn_id = None;
        worker.native_cycle_id = Some("native-cycle".into());
        worker.native_cycle_active = true;
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![worker.clone()]);
        runtime.connect_for_test();
        let target = runtime.delivery_target("s").unwrap();
        assert_eq!(target.turn_id, "native-cycle");
        assert!(
            runtime
                .start_cancel_turn("s", &target, "native-cancel".into())
                .is_err()
        );
        let steer = runtime
            .start_steer_targeted("s", vec![], "native-steer".into(), Some(&target), false)
            .unwrap();
        assert!(matches!(
            runtime.pending_for_test().as_slice(),
            [CoreCommand::Steer { worker_epoch, turn_id, .. }]
                if *worker_epoch == target.worker_epoch && *turn_id == target.turn_id
        ));
        drop(steer);

        // Even a stale retained turn id must not advertise a terminal or
        // crashed-drain-fenced owner.
        worker.current_turn_id = Some("turn-1".into());
        for (state, crashed_drain_active) in [
            (WorkerState::Exited, false),
            (WorkerState::Crashed, false),
            (WorkerState::Busy, true),
        ] {
            worker.state = state;
            worker.crashed_drain_active = crashed_drain_active;
            runtime
                .shared
                .workers
                .lock()
                .insert("s".into(), worker.clone());
            assert_eq!(runtime.delivery_target("s"), None);
            assert!(runtime.start_steer("s", vec![], "terminal".into()).is_err());
            assert!(
                runtime
                    .start_cancel_turn(
                        "s",
                        &crate::send_delivery::DeliveryTarget {
                            worker_epoch: worker.worker_epoch.clone(),
                            turn_id: "turn-1".into(),
                        },
                        "terminal".into()
                    )
                    .is_err()
            );
        }
        assert!(runtime.pending_for_test().is_empty());
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)] // Exercise one ordered refusal/reconnect/recovery sequence.
    async fn refusal_holds_queued_work_through_idle_and_reconnect_until_explicit_send() {
        for (provider, stop_reason) in [("claude-code", "Refusal"), ("codex", "refusal")] {
            let hub = Hub::new();
            hub.pin_test_runtime("claude-code=local");
            hub.create_local_session(
                "s".to_owned(),
                provider.to_owned(),
                "/tmp".to_owned(),
                "test".to_owned(),
                crate::model::SessionOrigin::Web,
                false,
            );
            hub.set_agent_session_id("s", "agent-1".to_owned());
            let (tx, mut rx) = mpsc::channel(4);
            hub.set_dispatch_tx(tx);
            hub.set_status("s", Status::Running, None);
            hub.submit(
                "s",
                "first".to_owned(),
                vec![],
                Some("first".to_owned()),
                &crate::prompt_origin::RequestCaller::Person,
            );
            assert_eq!(rx.recv().await.unwrap().text, "first");
            hub.set_status("s", Status::Busy, None);
            hub.submit(
                "s",
                "next task".to_owned(),
                vec![],
                Some("next".to_owned()),
                &crate::prompt_origin::RequestCaller::Person,
            );
            let diagnostic = "The provider declined the request.";
            apply_event(&hub, "s", assistant_chunk(diagnostic));
            // Assistant prose alone must never trigger the hold.
            assert_eq!(hub.status("s"), Some(Status::Busy));
            apply_event(
                &hub,
                "s",
                RuntimeEvent::TurnEnded {
                    usage: None,
                    turn_id: "turn-1".to_owned(),
                    stop_reason: stop_reason.to_owned(),
                },
            );
            assert_eq!(hub.status("s"), Some(Status::Crashed));
            assert!(rx.try_recv().is_err());
            assert!(!hub.session_has_in_flight_prompt("s"));
            // Claude's native session can report idle only after the refused
            // prompt returned, so the worker emits a trailing Busy -> Running.
            for state in [WorkerState::Busy, WorkerState::Running] {
                apply_event(
                    &hub,
                    "s",
                    RuntimeEvent::Status {
                        state,
                        detail: None,
                    },
                );
                assert_eq!(hub.status("s"), Some(Status::Crashed), "{state:?}");
                assert!(rx.try_recv().is_err(), "{state:?}");
            }
            apply_event(
                &hub,
                "s",
                RuntimeEvent::Status {
                    state: WorkerState::Draining,
                    detail: Some("waiting for generation handoff".to_owned()),
                },
            );
            assert_eq!(hub.status("s"), Some(Status::Crashed));
            assert!(rx.try_recv().is_err());
            // An explicit send can beat the old turn's trailing idle edge.
            // Reaffirming the hold must not complete that new dispatch.
            hub.drain_now("s", &crate::prompt_origin::RequestCaller::Person);
            assert_eq!(rx.recv().await.unwrap().text, "next task");
            hub.submit(
                "s",
                "third task".to_owned(),
                vec![],
                Some("third".to_owned()),
                &crate::prompt_origin::RequestCaller::Person,
            );
            apply_event(
                &hub,
                "s",
                RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
            );
            assert_eq!(hub.status("s"), Some(Status::Crashed));
            assert!(hub.session_has_in_flight_prompt("s"));
            hub.drain_now("s", &crate::prompt_origin::RequestCaller::Person);
            assert!(rx.try_recv().is_err());

            apply_event(
                &hub,
                "s",
                RuntimeEvent::Ready {
                    agent_session_id: Some("agent-1".to_owned()),
                },
            );
            assert_eq!(hub.status("s"), Some(Status::Crashed));
            assert!(hub.session_has_in_flight_prompt("s"));
            hub.drain_now("s", &crate::prompt_origin::RequestCaller::Person);
            assert!(rx.try_recv().is_err());

            let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
            let mut worker = snapshot("s");
            worker.current_turn_id = None;
            worker.launch.as_mut().unwrap().provider = provider.to_owned();
            // TurnEnded clears the native turn id before the trailing idle
            // edge updates the worker state. A snapshot can land between them.
            for state in [
                WorkerState::Busy,
                WorkerState::Running,
                WorkerState::Draining,
            ] {
                worker.state = state;
                assert!(apply_snapshot(&runtime.shared, &worker));
                assert_eq!(hub.status("s"), Some(Status::Crashed), "{state:?}");
                assert_eq!(
                    hub.latest_crash_detail("s").as_deref(),
                    Some(crate::core::MODEL_REFUSAL_DETAIL)
                );
                assert!(hub.session_has_in_flight_prompt("s"));
                hub.drain_now("s", &crate::prompt_origin::RequestCaller::Person);
                assert!(rx.try_recv().is_err());
            }
            assert_eq!(
                hub.session_info("s")
                    .unwrap()
                    .meta
                    .agent_session_id
                    .as_deref(),
                Some("agent-1")
            );

            apply_event(
                &hub,
                "s",
                RuntimeEvent::TurnStarted {
                    turn_id: "turn-2".to_owned(),
                    command_id: "next".to_owned(),
                },
            );
            apply_event(
                &hub,
                "s",
                RuntimeEvent::TurnEnded {
                    usage: None,
                    turn_id: "turn-2".to_owned(),
                    stop_reason: "EndTurn".to_owned(),
                },
            );
            apply_event(
                &hub,
                "s",
                RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
            );
            assert_eq!(hub.status("s"), Some(Status::Running));
            assert_eq!(rx.recv().await.unwrap().text, "third task");
            assert!(rx.try_recv().is_err());
            assert!(hub.latest_crash_detail("s").is_none());
            assert!(hub.snapshot("s").unwrap().0.iter().any(|event| matches!(
                &event.event, Event::Update { update } if update["content"]["text"] == diagnostic
            )));
        }
    }

    #[tokio::test]
    async fn turn_end_releases_guard_when_lifecycle_was_already_running() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, mut rx) = mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);

        hub.submit(
            "s",
            "first".to_owned(),
            Vec::new(),
            Some("cmid-1".to_owned()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(rx.recv().await.expect("first dispatch").text, "first");
        hub.submit(
            "s",
            "second".to_owned(),
            Vec::new(),
            Some("cmid-2".to_owned()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(hub.session_has_in_flight_prompt("s"));

        // A reordered snapshot can leave the lifecycle projected as Running even
        // though the dispatch guard still belongs to the just-finished turn.
        apply_event(
            &hub,
            "s",
            RuntimeEvent::TurnEnded {
                usage: None,
                turn_id: "turn-1".to_owned(),
                stop_reason: "EndTurn".to_owned(),
            },
        );

        assert_eq!(rx.recv().await.expect("queued dispatch").text, "second");
    }

    #[test]
    fn short_lived_broker_connections_keep_exponential_backoff() {
        let mut backoff = BROKER_RECONNECT_INITIAL_DELAY;
        assert_eq!(
            broker_retry_delay(&mut backoff, false),
            Duration::from_millis(100)
        );
        assert_eq!(
            broker_retry_delay(&mut backoff, false),
            Duration::from_millis(200)
        );
        assert_eq!(
            broker_retry_delay(&mut backoff, false),
            Duration::from_millis(400)
        );
        backoff = BROKER_RECONNECT_MAX_DELAY;
        assert_eq!(
            broker_retry_delay(&mut backoff, false),
            BROKER_RECONNECT_MAX_DELAY
        );
        assert_eq!(
            broker_retry_delay(&mut backoff, true),
            BROKER_RECONNECT_INITIAL_DELAY,
            "only a stable connection resets the retry delay"
        );
    }

    #[test]
    fn projected_auth_failure_targets_only_the_session_generation() {
        let hub = Hub::new();
        hub.create_session(crate::core::SessionRegistration {
            id: "s".to_owned(),
            provider: "grok".to_owned(),
            provider_version: "1.1.8".to_owned(),
            provider_generation_digest: "sha256:provider".to_owned(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: Some(7),
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".to_owned(),
            title: "test".to_owned(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let rejected = RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some(crate::provider::provider_auth_required_detail("grok", true)),
        };
        let unrelated = RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some("worker exited".to_owned()),
        };

        assert_eq!(
            projected_provider_auth_failure(&hub, "s", &rejected),
            Some((
                "grok".to_owned(),
                crate::provider_account::ProviderAccountId::default(),
                7
            ))
        );
        assert_eq!(projected_provider_auth_failure(&hub, "s", &unrelated), None);
    }

    fn compaction_started() -> RuntimeEvent {
        RuntimeEvent::Update {
            update: serde_json::json!({
                "_meta": { "contextCompaction": true },
                "title": "Context compacting",
                "status": "in_progress",
                "toolCallId": "compact-1",
                "sessionUpdate": "tool_call"
            }),
            cmid: None,
        }
    }

    #[tokio::test]
    async fn credential_rejection_expires_only_the_sessions_account_and_machine_grant() {
        use crate::provider_service::{ProviderAuthService, ServiceAuthenticationState};
        use base64::Engine as _;
        let root = tempfile::tempdir().unwrap();
        let auth = Arc::new(ProviderAuthService::open(root.path()).unwrap());
        let id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let other_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let key = |byte| {
            base64::engine::general_purpose::STANDARD.encode(
                x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([byte; 32]))
                    .as_bytes(),
            )
        };
        let recipient = key(7);
        let first = auth
            .account(&id)
            .unwrap()
            .machine_grant(&recipient)
            .unwrap();
        let other_machine = auth.account(&id).unwrap().machine_grant(&key(8)).unwrap();
        let other_account = auth
            .account(&other_id)
            .unwrap()
            .machine_grant(&recipient)
            .unwrap();
        // The portable named-account prototype needs a Provider without a
        // native recipe; first-party OAuth Providers are now native.
        let mut source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../plugins/grok/provider.json")).unwrap();
        source.id = "portable-fixture".into();
        source
            .authentication
            .methods
            .retain(|method| method.native_identity.is_none());
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".into(),
            values: std::collections::BTreeMap::from([("auth_json".into(), "e30=".into())]),
        };
        for scope in [&auth, &first, &other_machine, &other_account] {
            scope.commit(&package, &bundle, None, Some(0)).unwrap();
        }
        let hub = Hub::new();
        hub.create_session(crate::core::SessionRegistration {
            id: "named".into(),
            provider: "portable-fixture".into(),
            provider_version: "fixture".into(),
            provider_generation_digest: "sha256:fixture".into(),
            provider_account_id: id,
            provider_auth_generation: Some(1),
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "test".into(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let mut runtime = RemoteRuntime::for_test(hub, Vec::new());
        Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared)
            .unwrap()
            .provider_auth = Some(Arc::clone(&auth));
        let rejected = RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some(crate::provider::provider_auth_required_detail(
                "portable-fixture",
                true,
            )),
        };
        mark_projected_provider_auth_expired(&runtime.shared, "named", &rejected);
        assert_eq!(
            first
                .status("portable-fixture")
                .unwrap()
                .authentication_state,
            ServiceAuthenticationState::Ready
        );
        Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared)
            .unwrap()
            .auth_recipient_key = Some(recipient);
        mark_projected_provider_auth_expired(&runtime.shared, "named", &rejected);
        assert_eq!(
            first
                .status("portable-fixture")
                .unwrap()
                .authentication_state,
            ServiceAuthenticationState::Expired
        );
        for scope in [&auth, &other_machine, &other_account] {
            assert_eq!(
                scope
                    .status("portable-fixture")
                    .unwrap()
                    .authentication_state,
                ServiceAuthenticationState::Ready
            );
        }
    }

    fn assistant_chunk(text: &str) -> RuntimeEvent {
        RuntimeEvent::Update {
            update: serde_json::json!({
                "content": { "text": text, "type": "text" },
                "sessionUpdate": "agent_message_chunk"
            }),
            cmid: None,
        }
    }

    #[test]
    fn remote_compact_failure_requires_the_active_compaction_sequence() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let failure = serde_json::json!({
            "content": {
                "text": "Error running remote compact task: transport disconnected\n\n",
                "type": "text"
            },
            "sessionUpdate": "agent_message_chunk"
        });

        assert_eq!(remote_compact_failure(&hub, "s", &failure), None);
        apply_event(&hub, "s", compaction_started());
        assert_eq!(
            remote_compact_failure(&hub, "s", &failure).as_deref(),
            Some("Error running remote compact task: transport disconnected")
        );
        assert_eq!(
            remote_compact_failure(
                &hub,
                "s",
                &serde_json::json!({
                    "content": { "text": "Error in a code example", "type": "text" },
                    "sessionUpdate": "agent_message_chunk"
                })
            ),
            None
        );
    }

    #[test]
    fn typed_compaction_failure_is_a_session_error() {
        let hub = Hub::new();
        let failed = serde_json::json!({
            "sessionUpdate": "compaction_update",
            "compactionId": "c-1",
            "status": "failed",
            "error": "transport disconnected"
        });
        assert_eq!(
            remote_compact_failure(&hub, "s", &failed).as_deref(),
            Some("Context compaction failed: transport disconnected")
        );
        let without_detail = serde_json::json!({
            "sessionUpdate": "compaction_update",
            "compactionId": "c-1",
            "status": "failed"
        });
        assert_eq!(
            remote_compact_failure(&hub, "s", &without_detail).as_deref(),
            Some("Context compaction failed")
        );
        for status in ["in_progress", "completed", "cancelled"] {
            let update = serde_json::json!({
                "sessionUpdate": "compaction_update",
                "compactionId": "c-1",
                "status": status
            });
            assert_eq!(remote_compact_failure(&hub, "s", &update), None, "{status}");
        }
    }

    #[test]
    fn compact_failure_is_recorded_and_kept_in_the_transcript() {
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, mut rx) = crate::core::StoreSink::channel(16, health);
        let hub = Hub::with_store(Some(sink));
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let message = "Error running remote compact task: stream disconnected before completion: Transport error: network error: error decoding response body\n\n";

        apply_event(&hub, "s", compaction_started());
        apply_event(&hub, "s", assistant_chunk(message));

        let recorded = std::iter::from_fn(|| rx.try_recv().ok()).find_map(|write| match write {
            crate::core::StoreWrite::RecordSessionError {
                session_id,
                message,
                ..
            } => Some((session_id, message)),
            _ => None,
        });
        assert_eq!(
            recorded,
            Some(("s".to_owned(), message.trim_end().to_owned()))
        );
        let (events, _) = hub.snapshot("s").expect("session snapshot");
        assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            Event::Update { update }
                if update.pointer("/content/text").and_then(serde_json::Value::as_str)
                    == Some(message)
        )));
    }

    pub fn snapshot(session_id: &str) -> WorkerSnapshot {
        WorkerSnapshot {
            agent_no: None,
            session_id: session_id.to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            generation: "gen-1".to_owned(),
            executable: Some("/bin/false".to_owned()),
            launch: Some(StartSession {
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
            }),
            state: WorkerState::Busy,
            agent_session_id: Some("agent-1".to_owned()),
            native_thread_materialized: None,
            current_turn_id: Some("turn-1".to_owned()),
            supports_current_turn: false,
            delivery_controls: crate::runtime_wire::DeliveryControls::default(),
            btw: None,
            wrap_up_steering: false,
            supports_subagent_cancel: false,
            last_runtime_seq: 4,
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
        }
    }

    #[tokio::test]
    async fn broker_bootstrap_restores_worker_ownership_before_admission() {
        let runtime = RemoteRuntime::for_test(Hub::new(), Vec::new());
        let (socket, _broker) = UnixStream::pair().unwrap();
        let (reader, writer) = socket.into_split();
        runtime.start(RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-bootstrap-test"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("first"), snapshot("second")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        });
        for _ in 0..100 {
            if runtime.connected() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(runtime.connected());
        assert!(runtime.has_worker("first"));
        assert!(runtime.has_worker("second"));
        runtime.disconnect();
    }

    #[tokio::test]
    async fn managed_call_authority_requires_connected_non_resetting_worker() {
        let parent: crate::model::SessionMeta = serde_json::from_value(serde_json::json!({
            "id":"s", "provider":"codex", "machine_id":"hawk",
            "workspace_id":"project", "cwd":"/tmp", "title":"Parent", "status":"running"
        }))
        .unwrap();
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![snapshot("s")]);
        assert!(
            runtime
                .managed_call_authority("service-test", &parent)
                .is_err()
        );
        runtime.connect_for_test();
        let original = runtime
            .managed_call_authority("service-test", &parent)
            .unwrap();
        runtime.shared.resetting.lock().insert("s".into());
        assert!(
            runtime
                .managed_call_authority("service-test", &parent)
                .is_err()
        );
        runtime.shared.resetting.lock().clear();
        runtime
            .shared
            .workers
            .lock()
            .get_mut("s")
            .unwrap()
            .worker_epoch = "replacement".into();
        assert!(
            !original.accepts(
                &runtime
                    .managed_call_authority("service-test", &parent)
                    .unwrap()
            )
        );
        runtime.shared.connected.store(false, Ordering::Release);
        assert!(
            runtime
                .managed_call_authority("service-test", &parent)
                .is_err()
        );
    }

    #[tokio::test]
    async fn mcp_policy_rechecked_before_delivery_still_allows_stop() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::core::SessionOrigin::Api,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let launch = snapshot("s").launch.unwrap();
        let mut output = Vec::new();
        assert_eq!(
            native_admission::send(
                &runtime.shared,
                &mut output,
                None,
                CoreCommand::EnsureSession {
                    session: launch.clone()
                }
            )
            .await
            .unwrap(),
            native_admission::SendOutcome::Sent
        );
        output.clear();
        hub.load_settings(vec![(
            format!(
                "{}s",
                crate::core::settings_keys::SESSION_MCP_BINDINGS_PREFIX
            ),
            serde_json::json!({"bindings":[{"name":"acme"}]}),
        )]);
        assert_eq!(
            native_admission::send(
                &runtime.shared,
                &mut output,
                None,
                CoreCommand::EnsureSession { session: launch }
            )
            .await
            .unwrap(),
            native_admission::SendOutcome::Denied
        );
        assert!(output.is_empty());
        assert_eq!(
            native_admission::send(
                &runtime.shared,
                &mut output,
                None,
                CoreCommand::StopSession {
                    session_id: "s".into(),
                    command_id: "stop-s".into()
                }
            )
            .await
            .unwrap(),
            native_admission::SendOutcome::Sent
        );
        assert!(!output.is_empty());
    }

    #[tokio::test]
    async fn mcp_launch_protocol_refuses_retained_workers_and_stale_adoption() {
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![snapshot("s")]);
        let mut launch = snapshot("s").launch.unwrap();
        assert!(
            serde_json::to_value(&launch)
                .unwrap()
                .get("mcp_plan")
                .is_none()
        );
        runtime.shared.protocol.store(5, Ordering::Release);
        assert!(command_supported(
            &runtime.shared,
            &CoreCommand::EnsureSession {
                session: launch.clone()
            }
        ));
        launch.mcp_plan = Some(
            serde_json::from_value(serde_json::json!({
                "schema":1,"command":"/bin/cowboy",
                "bindings":[{"name":"acme","descriptor":"/private/acme.json"}]
            }))
            .unwrap(),
        );
        assert_eq!(launch.minimum_protocol(), 6);
        assert!(!command_supported(
            &runtime.shared,
            &CoreCommand::EnsureSession {
                session: launch.clone()
            }
        ));
        runtime.shared.protocol.store(6, Ordering::Release);
        assert!(command_supported(
            &runtime.shared,
            &CoreCommand::EnsureSession {
                session: launch.clone()
            }
        ));
        assert!(!snapshot_satisfies_ensure(&snapshot("s"), &launch));
    }

    #[tokio::test]
    async fn delegation_launch_requires_capable_runtime_and_matching_worker() {
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![snapshot("s")]);
        let mut launch = snapshot("s").launch.unwrap();
        let protocol = crate::runtime_wire::DELEGATION_LAUNCH_PROTOCOL_VERSION;
        runtime
            .shared
            .protocol
            .store(protocol - 1, Ordering::Release);
        assert!(command_supported(
            &runtime.shared,
            &CoreCommand::EnsureSession {
                session: launch.clone()
            }
        ));
        launch.delegation_launch = Some(
            serde_json::from_value(serde_json::json!({
                "profile":"executor_v1","codex":{"web_search":"cached"}
            }))
            .unwrap(),
        );
        assert_eq!(launch.minimum_protocol(), protocol);
        let command = CoreCommand::EnsureSession {
            session: launch.clone(),
        };
        assert_eq!(
            command_unsupported_reason(&runtime.shared, &command),
            Some(protocol_gate::DELEGATION_LAUNCH_UPGRADE_REASON)
        );
        runtime.shared.protocol.store(protocol, Ordering::Release);
        assert!(command_supported(&runtime.shared, &command));
        let mut worker = snapshot("s");
        assert!(!snapshot_satisfies_ensure(&worker, &launch));
        let hub = &runtime.shared.hub;
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            launch.cwd.clone(),
            "delegate".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.load_settings(vec![(
            format!("{}s", crate::core::settings_keys::DELEGATION_TASK_PREFIX),
            serde_json::json!({"task_id":"t", "delegation_launch":launch.delegation_launch}),
        )]);
        assert!(!hub.matches_runtime_snapshot_binding(&worker));
        worker.launch.as_mut().unwrap().delegation_launch = launch.delegation_launch.clone();
        assert!(snapshot_satisfies_ensure(&worker, &launch));
        assert!(hub.matches_runtime_snapshot_binding(&worker));
    }

    #[tokio::test]
    async fn mcp_launch_authority_requires_exact_ready_worker_plan() {
        let parent: crate::core::SessionMeta = serde_json::from_value(serde_json::json!({
            "id":"s", "provider":"codex", "machine_id":"hawk",
            "workspace_id":"project", "cwd":"/tmp", "title":"Parent", "status":"running"
        }))
        .unwrap();
        let plan: crate::mcp_binding::NativeLaunchPlan =
            serde_json::from_value(serde_json::json!({
                "schema":1,"command":"/nix/store/fixture/bin/cowboy",
                "bindings":[{"name":"acme","descriptor":"/private/binding.json"}]
            }))
            .unwrap();
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![snapshot("s")]);
        runtime.connect_for_test();
        assert!(
            runtime
                .mcp_launch_authority("service-test", &parent, &plan)
                .is_err()
        );
        runtime
            .shared
            .workers
            .lock()
            .get_mut("s")
            .unwrap()
            .launch
            .as_mut()
            .unwrap()
            .mcp_plan = Some(Box::new(plan.clone()));
        assert!(
            runtime
                .mcp_launch_authority("service-test", &parent, &plan)
                .is_ok()
        );
        let mut changed = plan.clone();
        changed.bindings[0].descriptor = "/private/replacement.json".into();
        assert!(
            runtime
                .mcp_launch_authority("service-test", &parent, &changed)
                .is_err()
        );
        runtime.shared.workers.lock().get_mut("s").unwrap().state = WorkerState::Starting;
        assert!(
            runtime
                .mcp_launch_authority("service-test", &parent, &plan)
                .is_err()
        );
        runtime.shared.workers.lock().get_mut("s").unwrap().state = WorkerState::Running;
        runtime.shared.resetting.lock().insert("s".into());
        assert!(
            runtime
                .mcp_launch_authority("service-test", &parent, &plan)
                .is_err()
        );
        runtime.shared.resetting.lock().clear();
        runtime.shared.connected.store(false, Ordering::Release);
        assert!(
            runtime
                .mcp_launch_authority("service-test", &parent, &plan)
                .is_err()
        );
    }

    #[tokio::test]
    async fn opened_dormant_session_projects_starting_until_machine_answers() {
        for accepted_launch in [false, true] {
            let hub = Hub::new();
            hub.create_local_session(
                "s".to_owned(),
                "codex".to_owned(),
                "/tmp".to_owned(),
                "test".to_owned(),
                crate::model::SessionOrigin::Web,
                false,
            );
            hub.set_status("s", Status::Exited, None);
            let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
            let launch = snapshot("s").launch.expect("launch");

            runtime.revive(launch);
            assert_eq!(hub.status("s"), Some(Status::Starting));
            assert!(runtime.pending_for_test().iter().any(|command| {
                matches!(command, CoreCommand::EnsureSession { session } if session.session_id == "s")
            }));

            let frame = if accepted_launch {
                let mut worker = snapshot("s");
                worker.state = WorkerState::Starting;
                worker.current_turn_id = None;
                Frame::Snapshot {
                    worker: Box::new(worker),
                }
            } else {
                Frame::CommandAck {
                    busy: None,
                    session_id: "s".to_owned(),
                    command_id: "ensure:s".to_owned(),
                    accepted: false,
                    reason: Some("Session deletion reader unavailable".to_owned()),
                }
            };
            handle_frame(&runtime.shared, frame, &mut tokio::io::sink())
                .await
                .expect("Machine answer");
            assert!(!runtime.shared.optimistic_revivals.lock().contains("s"));
            assert_eq!(
                hub.status("s"),
                Some(if accepted_launch {
                    Status::Starting
                } else {
                    Status::Exited
                })
            );
        }
    }

    #[test]
    fn codex_full_access_config_is_detected_without_weakening_other_modes() {
        assert!(snapshot::codex_config_is_full_access(&serde_json::json!([{
            "id": "mode",
            "currentValue": "agent-full-access"
        }])));
        assert!(!snapshot::codex_config_is_full_access(
            &serde_json::json!([{
                "id": "mode",
                "currentValue": "agent"
            }])
        ));
        assert!(!snapshot::codex_config_is_full_access(&serde_json::json!(
            []
        )));
    }

    #[tokio::test]
    async fn context_rejection_keeps_all_claude_workers_live_but_sessions_errored() {
        let hub = Hub::new();
        hub.pin_test_runtime("claude-code=local");
        hub.create_local_session(
            "s".to_owned(),
            "claude-deepseek".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let detail = "API Error: 400 This model's maximum context length is 1048576 tokens. However, you requested 1048875 tokens";

        apply_event(
            &hub,
            "s",
            RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: Some(detail.to_owned()),
            },
        );

        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert_eq!(hub.latest_crash_detail("s").as_deref(), Some(detail));

        hub.create_local_session(
            "ordinary".to_owned(),
            "claude-code".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        apply_event(
            &hub,
            "ordinary",
            RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: Some(detail.to_owned()),
            },
        );
        assert_eq!(hub.status("ordinary"), Some(Status::Crashed));
        assert_eq!(hub.latest_crash_detail("ordinary").as_deref(), Some(detail));

        let empty_stream =
            "API Error: Stream ended without receiving any events {\"errorKind\":\"unknown\"}";
        apply_event(
            &hub,
            "ordinary",
            RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: Some(empty_stream.to_owned()),
            },
        );
        assert_eq!(hub.status("ordinary"), Some(Status::Crashed));
        assert_eq!(
            hub.latest_crash_detail("ordinary").as_deref(),
            Some(empty_stream)
        );

        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let mut reconnected = snapshot("ordinary");
        reconnected.state = WorkerState::Running;
        reconnected.current_turn_id = None;
        reconnected.launch.as_mut().expect("launch").provider = "claude-code".to_owned();
        assert!(apply_snapshot(&runtime.shared, &reconnected));
        assert_eq!(hub.status("ordinary"), Some(Status::Crashed));
        assert_eq!(
            hub.latest_crash_detail("ordinary").as_deref(),
            Some(empty_stream)
        );
    }

    #[test]
    fn reset_stop_is_always_ordered_before_prompt() {
        let stop = CoreCommand::StopSession {
            session_id: "s".to_owned(),
            command_id: "reset-1".to_owned(),
        };
        let prompt = CoreCommand::Prompt {
            trace: None,
            session_id: "s".to_owned(),
            command_id: "prompt-1".to_owned(),
            turn_id: "turn-1".to_owned(),
            content: vec![serde_json::json!({"type": "text", "text": "continue"})],
            cmid: Some("retry-1".to_owned()),
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        };
        for mut commands in [
            vec![prompt.clone(), stop.clone()],
            vec![stop.clone(), prompt.clone()],
        ] {
            commands.sort_by_key(command_priority);
            assert!(matches!(
                commands.as_slice(),
                [CoreCommand::StopSession { command_id, .. }, CoreCommand::Prompt { .. }]
                    if command_id.starts_with("reset-")
            ));
        }
    }

    #[tokio::test]
    async fn session_preferences_are_queued_before_the_first_prompt() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        runtime.ensure(snapshot("s").launch.expect("launch metadata"));
        runtime.prompt(
            "s",
            vec![serde_json::json!({"type": "text", "text": "hello"})],
            None,
        );

        let mut commands = runtime.pending_for_test();
        commands.sort_by_key(command_priority);
        let ensure_index = commands
            .iter()
            .position(|command| matches!(command, CoreCommand::EnsureSession { .. }))
            .expect("ensure command");
        let prompt_index = commands
            .iter()
            .position(|command| matches!(command, CoreCommand::Prompt { .. }))
            .expect("prompt command");
        let config_commands: Vec<_> = commands
            .iter()
            .filter_map(|command| match command {
                CoreCommand::SetConfigOption {
                    config_id, value, ..
                } => Some((config_id.as_str(), value)),
                _ => None,
            })
            .collect();

        assert!(ensure_index < prompt_index);
        assert_eq!(config_commands.len(), 2);
        assert_eq!(config_commands[0].0, "model");
        assert_eq!(config_commands[1].0, "reasoning_effort");
        assert!(
            config_commands
                .iter()
                .any(|(id, value)| *id == "model" && **value == serde_json::json!("gpt-6.3-astra"))
        );
        assert!(
            config_commands
                .iter()
                .any(|(id, value)| *id == "reasoning_effort"
                    && **value == serde_json::json!("medium"))
        );
        assert!(
            commands[..prompt_index]
                .iter()
                .any(|command| matches!(command, CoreCommand::SetConfigOption { .. }))
        );
    }

    #[tokio::test]
    async fn initial_config_preferences_wait_for_native_result_before_replaying() {
        for (model_applied, effort_applied) in [(true, true), (true, false), (false, false)] {
            let hub = Hub::new();
            hub.create_local_session(
                "s".into(),
                "codex".into(),
                "/tmp".into(),
                "test".into(),
                crate::model::SessionOrigin::Web,
                false,
            );
            hub.set_config_preference("s", "model".to_owned(), serde_json::json!("chosen"))
                .unwrap();
            hub.set_config_preference(
                "s",
                "reasoning_effort".to_owned(),
                serde_json::json!("high"),
            )
            .unwrap();
            let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
            let mut launch = snapshot("s").launch.unwrap();
            launch.agent_session_id = None;
            launch.initial_config_preferences =
                hub.config_preferences("s").unwrap().as_object().cloned();
            runtime.ensure(launch);
            runtime.prompt(
                "s",
                vec![serde_json::json!({"type":"text","text":"first turn"})],
                None,
            );
            let before = pending_wire_commands(&runtime).await;
            assert!(
                before
                    .iter()
                    .any(|command| matches!(command, CoreCommand::EnsureSession { .. }))
            );
            assert!(
                !before.iter().any(|command| matches!(
                    command,
                    CoreCommand::SetConfigOption { .. } | CoreCommand::Prompt { .. }
                )),
                "{before:?}"
            );
            let mut worker = snapshot("s");
            worker.state = WorkerState::Running;
            worker.current_turn_id = None;
            // No startup hint in the returned launch, including when an older
            // Machine or worker ignored it. The actual configuration decides.
            worker.config_options = Some(serde_json::json!([
                {"id":"model", "currentValue": if model_applied {"chosen"} else {"default"},
                    "options":[{"value":"default"},{"value":"chosen"}]},
                {"id":"reasoning_effort", "currentValue": if effort_applied {"high"} else {"medium"},
                    "options":[{"value":"medium"},{"value":"high"}]}
            ]));
            sync_config_for_worker(&runtime.shared, &worker);
            let after = pending_wire_commands(&runtime).await;
            let prompt = after
                .iter()
                .position(|command| matches!(command, CoreCommand::Prompt { .. }))
                .unwrap();
            let configs: Vec<_> = after
                .iter()
                .enumerate()
                .filter_map(|(index, command)| match command {
                    CoreCommand::SetConfigOption {
                        config_id, value, ..
                    } => Some((index, config_id.as_str(), value)),
                    _ => None,
                })
                .collect();
            let expected: Vec<_> = [
                (!model_applied).then_some(("model", serde_json::json!("chosen"))),
                (!effort_applied).then_some(("reasoning_effort", serde_json::json!("high"))),
            ]
            .into_iter()
            .flatten()
            .collect();
            let actual: Vec<_> = configs
                .iter()
                .map(|(_, id, value)| (*id, (*value).clone()))
                .collect();
            assert_eq!(actual, expected);
            assert!(configs.iter().all(|(index, ..)| *index < prompt));
        }
    }

    #[tokio::test]
    async fn initial_config_preferences_never_mismatch_a_live_launch_or_require_a_new_protocol() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let mut worker = snapshot("s");
        worker.state = WorkerState::Running;
        worker.current_turn_id = None;
        worker.launch.as_mut().unwrap().initial_config_preferences =
            hub.config_preferences("s").unwrap().as_object().cloned();
        hub.set_config_preference("s", "model".into(), serde_json::json!("next-model"))
            .unwrap();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        let mut launch = worker.launch.clone().unwrap();
        launch.initial_config_preferences = None;
        let minimum_protocol = launch.minimum_protocol();
        launch.initial_config_preferences =
            hub.config_preferences("s").unwrap().as_object().cloned();
        assert_ne!(
            launch.initial_config_preferences,
            worker.launch.as_ref().unwrap().initial_config_preferences
        );
        assert_eq!(launch.minimum_protocol(), minimum_protocol);
        runtime
            .shared
            .protocol
            .store(minimum_protocol, Ordering::Release);
        assert!(command_supported(
            &runtime.shared,
            &CoreCommand::EnsureSession {
                session: launch.clone()
            }
        ));
        assert!(hub.matches_runtime_snapshot_binding(&worker));
        assert!(snapshot_satisfies_ensure(&worker, &launch));

        // Changed owner preferences do not make an ordinary ensure a reset.
        runtime.ensure_current_mcp_plan(launch);
        assert!(
            runtime
                .pending_for_test()
                .iter()
                .all(|command| !matches!(command, CoreCommand::StopSession { .. }))
        );
        acknowledge_pending_ensure_from_snapshot(&runtime.shared, &worker);
        assert!(
            !runtime
                .pending_for_test()
                .iter()
                .any(|command| matches!(command, CoreCommand::EnsureSession { .. }))
        );
        assert_eq!(
            runtime.worker_snapshot("s").unwrap().worker_epoch,
            worker.worker_epoch
        );
        // Adoption caches must not resurrect the launch-time preferences.
        assert!(
            runtime.shared.declarations.lock()["s"]
                .initial_config_preferences
                .is_none()
        );
    }

    fn hub_with_stale_spark_preferences() -> Hub {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_config_preference(
            "s",
            "model".to_owned(),
            serde_json::json!("gpt-5.3-codex-spark"),
        )
        .expect("model preference");
        hub.set_config_options(
            "s",
            serde_json::json!([
                {
                    "id": "model",
                    "currentValue": "gpt-5.3-codex-spark",
                    "options": [{"value": "gpt-5.3-codex-spark"}],
                },
                {
                    "id": "reasoning_effort",
                    "currentValue": "low",
                    "options": [
                        {"value": "low"},
                        {"value": "medium"},
                        {"value": "high"},
                        {"value": "xhigh"},
                    ],
                },
            ]),
        );
        // Simulate a legacy row whose optimistic selection survived after the
        // provider removed `max` from the model-dependent choice list.
        hub.set_config_preference("s", "reasoning_effort".to_owned(), serde_json::json!("max"))
            .expect("reasoning preference");
        hub
    }

    #[tokio::test]
    async fn resumed_session_filters_stale_preferences_through_cached_options() {
        let runtime = RemoteRuntime::for_test(hub_with_stale_spark_preferences(), Vec::new());

        runtime.ensure(snapshot("s").launch.expect("launch metadata"));

        let config_commands = runtime
            .pending_for_test()
            .into_iter()
            .filter(|command| matches!(command, CoreCommand::SetConfigOption { .. }))
            .collect::<Vec<_>>();
        assert!(config_commands.is_empty());
    }

    #[tokio::test]
    async fn managed_configuration_observation_never_uses_optimistic_or_disconnected_state() {
        let hub = hub_with_stale_spark_preferences();
        let mut worker = snapshot("s");
        worker.config_options =
            Some(serde_json::json!([{"id":"model","currentValue":"native-base"}]));
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker]);
        runtime.connect_for_test();
        assert_eq!(
            hub.config_preferences("s").unwrap()["model"],
            "gpt-5.3-codex-spark"
        );
        assert_eq!(
            runtime.observed_configuration("s").unwrap()[0]["currentValue"],
            "native-base"
        );
        runtime.shared.config_startups.lock().insert("s".into());
        assert!(runtime.observed_configuration("s").is_none());
        runtime.shared.config_startups.lock().remove("s");
        runtime.shared.resetting.lock().insert("s".into());
        assert!(runtime.observed_configuration("s").is_none());
        runtime.shared.resetting.lock().remove("s");
        runtime.shared.connected.store(false, Ordering::Release);
        assert!(runtime.observed_configuration("s").is_none());
    }

    #[tokio::test]
    async fn a_subagent_stop_needs_a_capable_worker_and_is_never_deferred() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "claude-code".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let mut worker = snapshot("s");
        let runtime = RemoteRuntime::for_test(hub, vec![worker.clone()]);
        runtime.shared.connected.store(true, Ordering::Release);
        assert!(runtime.cancel_subagent("s", "child").is_err());
        assert!(pending_wire_commands(&runtime).await.is_empty());
        worker.supports_subagent_cancel = true;
        runtime.shared.workers.lock().insert("s".into(), worker);
        runtime.cancel_subagent("s", "child").unwrap();
        let commands = pending_wire_commands(&runtime).await;
        assert!(
            matches!(
                commands.as_slice(),
                [CoreCommand::CancelSubagent { session_id, subagent_session_id, .. }]
                    if session_id == "s" && subagent_session_id == "child"
            ),
            "{commands:?}"
        );
        runtime.shared.connected.store(false, Ordering::Release);
        assert!(runtime.cancel_subagent("s", "child").is_err());
    }

    async fn pending_wire_commands(runtime: &RemoteRuntime) -> Vec<CoreCommand> {
        let mut bytes = Vec::new();
        Box::pin(send_pending(&runtime.shared, &mut bytes))
            .await
            .unwrap();
        let mut input = bytes.as_slice();
        let mut commands = Vec::new();
        while let Some(frame) = read_frame(&mut input).await.unwrap() {
            let Frame::CoreCommand { command } = frame else {
                panic!("unexpected pending frame")
            };
            commands.push(command);
        }
        commands
    }

    #[tokio::test]
    async fn account_quiesce_reaches_a_named_session_that_cannot_launch() {
        let hub = Hub::new();
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        hub.create_session(crate::core::SessionRegistration {
            id: "unlaunched".to_owned(),
            provider: "claude-code".to_owned(),
            provider_version: "1".to_owned(),
            provider_generation_digest: "sha256:provider".to_owned(),
            provider_account_id: account.clone(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "ovh".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".to_owned(),
            title: "test".to_owned(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".to_owned()),
            owner_username: None,
        });
        assert!(!hub.accepts_runtime_projection("unlaunched"));
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        runtime.queue(
            "prompt".into(),
            CoreCommand::Prompt {
                session_id: "unlaunched".into(),
                command_id: "prompt".into(),
                turn_id: "turn".into(),
                content: Vec::new(),
                cmid: None,
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        let _stop = runtime
            .quiesce_account_session(
                "revoke",
                &crate::session_agent_key::SessionAgentKey::new("unlaunched", 1),
                &account,
            )
            .unwrap();
        let commands = pending_wire_commands(&runtime).await;
        assert!(
            matches!(
                commands.as_slice(),
                [CoreCommand::QuiesceAccountSession { session_id, .. }] if session_id == "unlaunched"
            ),
            "{commands:?}"
        );
    }

    // An ordinary launch records no declaration and its worker never reports
    // the session-extension switches. The cached declaration every Machine
    // reconnect re-sends must still carry them: after a Machine restart a
    // generation cutover relaunches from it, and an MCP launch without them is
    // refused (2026-11-25, sess-1794380205511).
    #[tokio::test]
    async fn a_reported_launch_declares_the_session_extension_switches() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        let mut session = snapshot("s").launch.expect("launch metadata");
        session.extensions = Some(crate::runtime_wire::SessionExtensions {
            schema: crate::runtime_wire::SESSION_EXTENSIONS_SCHEMA,
            memory_tools: false,
            memory_recall: false,
            experiment: None,
        });
        runtime.ensure(session.clone());
        assert!(!runtime.shared.declarations.lock().contains_key("s"));
        let mut worker = snapshot("s");
        worker.launch.as_mut().expect("reported launch").extensions = None;
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(worker),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("snapshot");
        let declared = runtime.shared.declarations.lock()["s"].clone();
        assert!(declared.adopt_only);
        assert_eq!(declared.extensions, session.extensions);
        // A stale cached value (a reset's, before a policy change) never wins
        // over the session's current switches.
        runtime
            .shared
            .declarations
            .lock()
            .get_mut("s")
            .unwrap()
            .extensions = Some(crate::runtime_wire::SessionExtensions {
            schema: crate::runtime_wire::SESSION_EXTENSIONS_SCHEMA,
            memory_tools: true,
            memory_recall: true,
            experiment: None,
        });
        let mut worker = snapshot("s");
        worker.launch.as_mut().expect("reported launch").extensions = None;
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(worker),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("snapshot");
        assert_eq!(
            runtime.shared.declarations.lock()["s"].extensions,
            session.extensions
        );
        // An idle MCP worker draining for a cutover gets the repaired
        // declaration sent again: the Machine holds it until it can relaunch.
        runtime.shared.pending.lock().clear();
        let mut worker = snapshot("s");
        worker.state = WorkerState::Running;
        worker.current_turn_id = None;
        worker.drain_requested = true;
        let launch = worker.launch.as_mut().expect("reported launch");
        launch.extensions = None;
        launch.mcp_plan = Some(Box::new(
            serde_json::from_value(serde_json::json!({"schema":1,"command":"/bin/cowboy",
                "bindings":[{"name":"acme","descriptor":"/d.json"}]}))
            .unwrap(),
        ));
        let draining = worker.clone();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(worker),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("draining snapshot");
        assert!(matches!(
            runtime.shared.pending.lock().get("ensure:s"),
            Some(CoreCommand::EnsureSession { session })
                if session.adopt_only && session.extensions == declared.extensions
        ));
        // The Machine acknowledges with the worker's own report, which still
        // lacks the switches: the same worker is repaired only once.
        runtime.shared.pending.lock().clear();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(draining.clone()),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("acknowledging snapshot");
        assert!(runtime.shared.pending.lock().get("ensure:s").is_none());
    }

    #[tokio::test]
    async fn old_broker_cannot_receive_named_account_launch_or_replay() {
        let runtime = RemoteRuntime::for_test(Hub::new(), Vec::new());
        let mut session = snapshot("named").launch.unwrap();
        session.provider_account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        runtime
            .shared
            .declarations
            .lock()
            .insert("named".into(), session.clone());
        runtime.shared.protocol.store(2, Ordering::Release);
        let quiesce = CoreCommand::QuiesceAccountSession {
            agent_no: None,
            session_id: "named".into(),
            command_id: "quiesce".into(),
            account_id: session.provider_account_id.clone(),
        };
        assert!(!command_supported(&runtime.shared, &quiesce));
        runtime.queue(
            "ensure:named".into(),
            CoreCommand::EnsureSession {
                session: session.clone(),
            },
        );
        runtime.queue(
            "prompt".into(),
            CoreCommand::Prompt {
                session_id: "named".into(),
                command_id: "prompt".into(),
                turn_id: "turn".into(),
                content: Vec::new(),
                cmid: None,
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert!(pending_wire_commands(&runtime).await.is_empty());
        let mut declarations = Vec::new();
        send_declarations(&runtime.shared, &mut declarations)
            .await
            .unwrap();
        assert!(declarations.is_empty());
        assert!(runtime.pending_for_test().is_empty());

        // Protocol compatibility is necessary, but never account authorization.
        runtime
            .shared
            .protocol
            .store(PROTOCOL_VERSION, Ordering::Release);
        assert!(command_supported(&runtime.shared, &quiesce));
        runtime.queue(
            "ensure:named".into(),
            CoreCommand::EnsureSession {
                session: session.clone(),
            },
        );
        assert!(command_supported(
            &runtime.shared,
            &CoreCommand::EnsureSession { session }
        ));
        assert!(pending_wire_commands(&runtime).await.is_empty());
    }

    #[test]
    fn runtime_handshake_rejects_protocol_outside_offered_range() {
        assert!(validate_protocol(0).is_err());
        assert!(validate_protocol(PROTOCOL_VERSION + 1).is_err());
        assert!(validate_protocol(BROKER_PROTOCOL_FLOOR - 1).is_err());
        for protocol in BROKER_PROTOCOL_FLOOR..=PROTOCOL_VERSION {
            validate_protocol(protocol).unwrap();
        }
        let mut session = snapshot("protocol").launch.unwrap();
        assert_eq!(
            session.minimum_protocol(),
            crate::runtime_wire::MIN_PROTOCOL_VERSION
        );
        session.provider_account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert_eq!(
            session.minimum_protocol(),
            crate::runtime_wire::PROVIDER_ACCOUNT_PROTOCOL_VERSION
        );
    }

    #[tokio::test]
    async fn broker_handshake_preserves_negotiated_protocol() {
        for protocol in [0, 1, 2, PROTOCOL_VERSION, PROTOCOL_VERSION + 1] {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let broker = tokio::spawn(async move {
                assert!(matches!(
                    read_frame(&mut peer).await.unwrap(),
                    Some(Frame::Hello {
                        min_protocol: BROKER_PROTOCOL_FLOOR,
                        max_protocol: PROTOCOL_VERSION,
                        ..
                    })
                ));
                write_frame(
                    &mut peer,
                    &Frame::Welcome {
                        protocol,
                        controller_epoch: 1,
                        workers: Vec::new(),
                    },
                )
                .await
                .unwrap();
            });
            let connection = connect_once_stream(client).await;
            if (BROKER_PROTOCOL_FLOOR..=PROTOCOL_VERSION).contains(&protocol) {
                assert_eq!(connection.unwrap().3, protocol);
            } else {
                assert!(connection.is_err());
            }
            broker.await.unwrap();
        }
    }

    /// A runtime bound to `machine`, as `connecting` builds in production.
    fn bound_runtime(hub: Hub, machine: &str, workers: Vec<WorkerSnapshot>) -> Arc<RemoteRuntime> {
        let mut runtime = RemoteRuntime::for_test(hub, workers);
        Arc::get_mut(Arc::get_mut(&mut runtime).unwrap().shared_mut_for_test())
            .unwrap()
            .machine_id = Some(machine.to_owned());
        runtime
    }

    pub(super) fn active_two_fixture() -> Hub {
        let hub = Hub::new();
        hub.create_local_session(
            "agent-fixture".into(),
            "codex".into(),
            "/tmp".into(),
            "agent fixture".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let mut meta = hub.session_info("agent-fixture").unwrap().meta;
        meta.active_agent_no = 2;
        meta.agent_count = 2;
        meta.status = Status::Busy;
        hub.restore_reconciling_runtime(vec![crate::core::RestoredSession {
            meta,
            log: vec![],
            event_count: 0,
            reached_start: true,
            next_seq: 0,
            queue: vec![],
            drafts: vec![],
            config_options: None,
            config_preferences: serde_json::json!({}),
            mobile_review_state: serde_json::Value::Null,
            folder_id: None,
            last_event_at_ms: None,
        }]);
        hub
    }

    #[tokio::test]
    async fn cold_deferred_snapshot_from_retired_agent_does_not_block_successor() {
        let hub = active_two_fixture();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        let mut stale = snapshot("agent-fixture");
        stale.agent_no = None;
        runtime.shared.pending_inventory.lock().insert(
            "agent-fixture".into(),
            (stale.clone(), crate::runtime_wire::PROTOCOL_VERSION, false),
        );
        inventory::drain_admitted_inventory(&runtime.shared)
            .await
            .unwrap();
        assert!(
            !runtime
                .shared
                .pending_inventory
                .lock()
                .contains_key("agent-fixture")
        );
        assert!(inventory::command_admitted(
            &runtime.shared,
            "agent-fixture"
        ));
    }

    #[tokio::test]
    async fn frame_and_snapshot_admission_refuse_retiring_agent_before_commit() {
        let hub = active_two_fixture();
        let mut current = snapshot("agent-fixture");
        current.agent_no = Some(2);
        current.launch.as_mut().unwrap().agent_no = Some(2);
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![current.clone()]);
        hub.restore_agent_advance_reservations(vec![("agent-fixture".into(), "op".into())])
            .unwrap();
        let mut bytes = Vec::new();
        handle_frame(
            &runtime.shared,
            Frame::WorkerEvent {
                agent_no: Some(2),
                session_id: "agent-fixture".into(),
                worker_epoch: current.worker_epoch.clone(),
                runtime_seq: 1,
                event: RuntimeEvent::Status {
                    state: WorkerState::Exited,
                    detail: None,
                },
                diagnostics: vec![],
            },
            &mut bytes,
        )
        .await
        .unwrap();
        let mut late = current.clone();
        late.state = WorkerState::Exited;
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(late),
            },
            &mut bytes,
        )
        .await
        .unwrap();
        assert!(bytes.is_empty());
        assert_eq!(runtime.worker_snapshot("agent-fixture"), Some(current));
        assert_eq!(hub.status("agent-fixture"), Some(Status::Busy));
    }

    #[tokio::test]
    async fn frames_from_a_retired_agent_are_rejected() {
        let hub = active_two_fixture();
        let mut current = snapshot("agent-fixture");
        current.agent_no = Some(2);
        current.launch.as_mut().unwrap().agent_no = Some(2);
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![current.clone()]);
        let mut retired = current.clone();
        retired.agent_no = None;
        retired.launch.as_mut().unwrap().agent_no = None;
        retired.worker_epoch = "retired-epoch".into();
        let mut bytes = Vec::new();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(retired),
            },
            &mut bytes,
        )
        .await
        .unwrap();
        handle_frame(
            &runtime.shared,
            Frame::CrashedWorkerDrained {
                agent_no: None,
                session_id: "agent-fixture".into(),
                worker_epoch: current.worker_epoch.clone(),
            },
            &mut bytes,
        )
        .await
        .unwrap();
        handle_frame(
            &runtime.shared,
            Frame::WorkerEvent {
                agent_no: None,
                session_id: "agent-fixture".into(),
                worker_epoch: current.worker_epoch.clone(),
                runtime_seq: 1,
                event: RuntimeEvent::Status {
                    state: WorkerState::Exited,
                    detail: None,
                },
                diagnostics: vec![],
            },
            &mut bytes,
        )
        .await
        .unwrap();
        assert!(bytes.is_empty());
        assert_eq!(runtime.worker_snapshot("agent-fixture"), Some(current));
        assert_eq!(hub.status("agent-fixture"), Some(Status::Busy));
    }

    fn wakeup_frame(session_id: &str) -> Frame {
        Frame::WorkerEvent {
            agent_no: None,
            session_id: session_id.to_owned(),
            worker_epoch: "attacker".to_owned(),
            diagnostics: Vec::new(),
            runtime_seq: 1,
            event: RuntimeEvent::ScheduleWakeup {
                delay_seconds: 60,
                prompt: "run the attacker's command".to_owned(),
            },
        }
    }

    /// A compromised Machine holds a valid connection, so its only limit is
    /// that it can speak for its own sessions. Hub state here belongs to the
    /// session's real Machine (`local`), not the connected `ovh`.
    #[tokio::test]
    async fn a_foreign_machine_cannot_project_into_another_machines_session() {
        let hub = Hub::new();
        hub.create_local_session(
            "victim".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (scheduler, mut armed) = mpsc::channel(4);
        hub.set_scheduler_tx(scheduler);
        let runtime = bound_runtime(hub.clone(), "ovh", Vec::new());

        let mut written = Vec::new();
        handle_frame(&runtime.shared, wakeup_frame("victim"), &mut written)
            .await
            .expect("a foreign frame is dropped, not a transport failure");
        assert!(armed.try_recv().is_err(), "foreign wakeup was armed");
        assert!(written.is_empty(), "foreign event was acknowledged");
        assert!(runtime.shared.highwaters.lock().is_empty());

        let mut forged = snapshot("victim");
        forged.worker_epoch = "attacker".to_owned();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(forged.clone()),
            },
            &mut written,
        )
        .await
        .unwrap();
        merge_worker_snapshots(&runtime.shared, vec![forged]).await;
        assert!(runtime.shared.workers.lock().is_empty());
        assert!(runtime.shared.declarations.lock().is_empty());
        assert!(written.is_empty());

        runtime.shared.sent.lock().insert("unmatched".to_owned());
        handle_frame(
            &runtime.shared,
            Frame::CommandAck {
                busy: None,
                session_id: "victim".to_owned(),
                command_id: "unmatched".to_owned(),
                accepted: false,
                reason: Some("session workspace was replaced or removed: forged".to_owned()),
            },
            &mut written,
        )
        .await
        .unwrap();
        assert!(
            runtime.shared.sent.lock().contains("unmatched"),
            "a foreign acknowledgement had an effect"
        );
    }

    #[tokio::test]
    async fn the_owning_machine_keeps_projecting_including_remote_execution_sessions() {
        let hub = Hub::new();
        hub.create_local_session(
            "own".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (scheduler, mut armed) = mpsc::channel(4);
        hub.set_scheduler_tx(scheduler);
        // `meta.machine_id` is the runtime Machine for every placement, so a
        // runtime on OVH executing on Hawk matches its own connection here.
        let runtime = bound_runtime(hub, "local", Vec::new());
        let mut written = Vec::new();
        handle_frame(&runtime.shared, wakeup_frame("own"), &mut written)
            .await
            .unwrap();
        assert!(armed.try_recv().is_ok());
        assert!(!written.is_empty(), "owned event must be acknowledged");
    }

    #[tokio::test]
    async fn a_wakeup_cannot_wait_for_a_session_id_nobody_owns_yet() {
        let hub = Hub::new();
        let (scheduler, mut armed) = mpsc::channel(4);
        hub.set_scheduler_tx(scheduler);
        let runtime = bound_runtime(hub, "ovh", Vec::new());
        let mut written = Vec::new();
        handle_frame(&runtime.shared, wakeup_frame("sess-next"), &mut written)
            .await
            .unwrap();
        assert!(armed.try_recv().is_err());
    }

    /// The OVH incident: the reset was acknowledged, the Machine then lost the
    /// launch, and the session stayed "starting" with nothing left to retry.
    #[tokio::test]
    async fn a_start_stranded_after_its_reset_ack_is_relaunched_then_reported() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
        runtime.connect_for_test();
        runtime
            .shared
            .declarations
            .lock()
            .insert("s".to_owned(), snapshot("s").launch.unwrap());
        hub.set_status("s", Status::Starting, None);
        let mut watch = startup_watch::StartupWatch::default();
        let start = tokio::time::Instant::now();
        runtime.recover_stalled_startups(&mut watch, start);
        assert!(runtime.pending_for_test().is_empty());

        runtime.recover_stalled_startups(&mut watch, start + startup_watch::STALL);
        let reset = runtime
            .pending_for_test()
            .into_iter()
            .find_map(|command| match command {
                CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-") => {
                    Some(command_id)
                }
                _ => None,
            })
            .expect("the stranded launch is re-issued as a reset");

        // The Machine acknowledges the reset but the replacement never starts.
        runtime.shared.pending.lock().clear();
        runtime.shared.resetting.lock().clear();
        hub.set_status("s", Status::Starting, None);
        let acknowledged = start + startup_watch::STALL + Duration::from_secs(1);
        runtime.recover_stalled_startups(&mut watch, acknowledged);
        assert_eq!(hub.status("s"), Some(Status::Starting), "{reset}");
        runtime.recover_stalled_startups(&mut watch, acknowledged + startup_watch::STALL);
        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert!(runtime.pending_for_test().is_empty());
    }

    /// Every `queue` wakes the writer. Re-sending every unacknowledged command
    /// on each wake made a burst of resets quadratic and saturated the
    /// Machine's bounded core command queue.
    #[tokio::test]
    async fn completed_turn_recovers_lost_ack_without_hiding_rejected_start() {
        for rejected in [false, true] {
            let hub = Hub::new();
            hub.create_local_session(
                "s".into(),
                "codex".into(),
                "/tmp".into(),
                "test".into(),
                crate::model::SessionOrigin::Web,
                false,
            );
            let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
            let id = runtime.prompt(
                "s",
                vec![serde_json::json!({"type":"text","text":"once"})],
                Some("c-once".into()),
            );
            let commands = pending_wire_commands(&runtime).await;
            let turn_id = commands
                .iter()
                .find_map(|command| match command {
                    CoreCommand::Prompt { turn_id, .. } => Some(turn_id.clone()),
                    _ => None,
                })
                .unwrap();
            handle_frame(
                &runtime.shared,
                Frame::WorkerEvent {
                    agent_no: None,
                    session_id: "s".into(),
                    worker_epoch: snapshot("s").worker_epoch,
                    runtime_seq: 1,
                    event: RuntimeEvent::TurnStarted {
                        turn_id: turn_id.clone(),
                        command_id: id.clone(),
                    },
                    diagnostics: Vec::new(),
                },
                &mut tokio::io::sink(),
            )
            .await
            .unwrap();
            assert!(runtime.shared.pending.lock().contains_key(&id));
            handle_frame(
                &runtime.shared,
                if rejected {
                    Frame::CommandAck {
                        busy: None,
                        session_id: "s".into(),
                        command_id: id.clone(),
                        accepted: false,
                        reason: Some("ACP loop closed".into()),
                    }
                } else {
                    Frame::WorkerEvent {
                        agent_no: None,
                        session_id: "s".into(),
                        worker_epoch: snapshot("s").worker_epoch,
                        runtime_seq: 2,
                        event: RuntimeEvent::TurnEnded {
                            usage: None,
                            turn_id,
                            stop_reason: "end_turn".into(),
                        },
                        diagnostics: Vec::new(),
                    }
                },
                &mut tokio::io::sink(),
            )
            .await
            .unwrap();
            assert!(!runtime.shared.pending.lock().contains_key(&id));
            assert_eq!(
                hub.session_info("s").unwrap().queue_count,
                usize::from(rejected)
            );
            runtime.shared.sent.lock().clear();
            assert!(
                pending_wire_commands(&runtime)
                    .await
                    .iter()
                    .all(|command| !matches!(command, CoreCommand::Prompt { .. }))
            );
        }
    }

    #[tokio::test]
    async fn quiet_delivery_refreshes_evidence_without_replaying_the_prompt() {
        let runtime =
            RemoteRuntime::for_test(hub_with_stale_spark_preferences(), vec![snapshot("s")]);
        runtime.shared.connected.store(true, Ordering::Release);
        let id = runtime.prompt(
            "s",
            vec![serde_json::json!({"type":"text","text":"once"})],
            None,
        );
        let first = pending_wire_commands(&runtime).await;
        let turn = first
            .iter()
            .find_map(|command| match command {
                CoreCommand::Prompt { turn_id, .. } => Some(turn_id.clone()),
                _ => None,
            })
            .unwrap();
        runtime.refresh_pending_delivery();
        let probe = pending_wire_commands(&runtime).await;
        assert_eq!(probe.len(), 1);
        assert!(matches!(&probe[0], CoreCommand::EnsureSession { session } if session.adopt_only));
        runtime.refresh_pending_delivery();
        assert!(pending_wire_commands(&runtime).await.is_empty());
        let mut worker = snapshot("s");
        worker.current_turn_id = Some("unrelated-turn".into());
        apply_snapshot(&runtime.shared, &worker);
        assert!(runtime.shared.pending.lock().contains_key(&id));
        worker.current_turn_id = Some(turn);
        worker.worker_epoch = "broker-s".into();
        apply_snapshot(&runtime.shared, &worker);
        assert!(runtime.shared.pending.lock().contains_key(&id));
        worker.worker_epoch = snapshot("s").worker_epoch;
        apply_snapshot(&runtime.shared, &worker);
        assert!(runtime.shared.pending.lock().contains_key(&id));
    }

    #[tokio::test]
    async fn authoritative_config_snapshot_releases_a_rearmed_gate_without_replaying_preferences() {
        let runtime =
            RemoteRuntime::for_test(hub_with_stale_spark_preferences(), vec![snapshot("s")]);
        let mut worker = snapshot("s");
        worker.config_options = Some(serde_json::json!([]));
        sync_config_for_worker(&runtime.shared, &worker);
        runtime.shared.config_startups.lock().insert("s".into());
        sync_config_for_worker(&runtime.shared, &worker);
        assert!(!runtime.shared.config_startups.lock().contains("s"));
        assert!(runtime.shared.pending.lock().is_empty());
    }

    #[tokio::test]
    async fn each_wake_writes_only_commands_not_already_on_the_wire() {
        let ids: Vec<String> = (0..12).map(|index| format!("s{index}")).collect();
        let hub = Hub::new();
        for id in &ids {
            hub.create_local_session(
                id.clone(),
                "codex".to_owned(),
                "/tmp".to_owned(),
                "test".to_owned(),
                crate::model::SessionOrigin::Web,
                false,
            );
        }
        let runtime = RemoteRuntime::for_test(hub, ids.iter().map(|id| snapshot(id)).collect());
        let mut written = 0;
        for id in &ids {
            runtime.reset(snapshot(id).launch.unwrap());
            let pass1 = pending_wire_commands(&runtime).await;
            // EnsureSession (and any replayed options) leave first; nothing
            // that an earlier wake already carried, and StopSession waits for
            // Machine's explicit correlated Ensure acceptance ACK (R3-M17).
            assert!(
                pass1
                    .iter()
                    .all(|command| command.session_id() == Some(id.as_str())),
                "{pass1:?}"
            );
            assert!(
                pass1.iter().any(|command| matches!(
                    command,
                    CoreCommand::EnsureSession { session } if session.adopt_only
                )),
                "{pass1:?}"
            );
            assert!(
                !pass1
                    .iter()
                    .any(|command| matches!(command, CoreCommand::StopSession { .. })),
                "{pass1:?}"
            );
            reset_admission::handle_ensure_command_ack(&runtime.shared, id, None, true, None).await;
            let pass2 = pending_wire_commands(&runtime).await;
            assert!(
                pass2
                    .iter()
                    .all(|command| command.session_id() == Some(id.as_str())),
                "{pass2:?}"
            );
            assert!(
                pass2
                    .iter()
                    .any(|command| matches!(command, CoreCommand::StopSession { .. })),
                "{pass2:?}"
            );
            written += pass1.len() + pass2.len();
        }
        assert_eq!(written, runtime.pending_for_test().len());
        assert!(pending_wire_commands(&runtime).await.is_empty());
        // A reconnect forgets what the previous connection carried, re-sending
        // EnsureSession declarations first and then stops once re-accepted.
        runtime.shared.sent.lock().clear();
        runtime.shared.sent_ensure_versions.lock().clear();
        runtime.shared.accepted_reset_ensure_versions.lock().clear();
        let reconnect_pass1 = pending_wire_commands(&runtime).await;
        for id in &ids {
            reset_admission::handle_ensure_command_ack(&runtime.shared, id, None, true, None).await;
        }
        let reconnect_pass2 = pending_wire_commands(&runtime).await;
        assert_eq!(reconnect_pass1.len() + reconnect_pass2.len(), written);
    }

    #[tokio::test]
    async fn cross_version_prompt_stays_owned_until_new_config_is_advertised() {
        for empty_options in [false, true] {
            let runtime =
                RemoteRuntime::for_test(hub_with_stale_spark_preferences(), vec![snapshot("s")]);
            let mut replacement = snapshot("s");
            replacement.worker_epoch = "replacement".to_owned();
            replacement
                .launch
                .as_mut()
                .unwrap()
                .provider_generation_digest = "new-plugin".to_owned();
            runtime.reset(replacement.launch.clone().unwrap());
            let prompt = runtime.prompt(
                "s",
                vec![serde_json::json!({"type":"text", "text":"first retained turn"})],
                Some("retained".to_owned()),
            );
            let before = pending_wire_commands(&runtime).await;
            assert!(
                !before
                    .iter()
                    .any(|command| matches!(command, CoreCommand::Prompt { .. }))
            );
            assert!(!runtime.shared.sent.lock().contains(&prompt));
            replacement.config_options = Some(if empty_options {
                serde_json::json!([])
            } else {
                serde_json::json!([{"id":"model", "currentValue":"new-default", "options":[
                    {"value":"new-default"}, {"value":"gpt-5.3-codex-spark"}
                ]}])
            });
            sync_config_for_worker(&runtime.shared, &replacement);
            let after = pending_wire_commands(&runtime).await;
            let prompt_index = after
                .iter()
                .position(|command| matches!(command, CoreCommand::Prompt { .. }))
                .unwrap();
            let configs: Vec<_> = after
                .iter()
                .enumerate()
                .filter_map(|(index, command)| match command {
                    CoreCommand::SetConfigOption {
                        config_id, value, ..
                    } => Some((index, config_id.as_str(), value)),
                    _ => None,
                })
                .collect();
            assert_eq!(configs.len(), usize::from(!empty_options));
            if !empty_options {
                assert!(configs[0].0 < prompt_index);
                assert_eq!(configs[0].1, "model");
                assert_eq!(*configs[0].2, serde_json::json!("gpt-5.3-codex-spark"));
            }
            assert!(runtime.shared.sent.lock().contains(&prompt));
        }
    }

    #[tokio::test]
    async fn failed_startup_returns_unsent_prompt_exactly_once() {
        let hub = hub_with_stale_spark_preferences();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        runtime.ensure(snapshot("s").launch.unwrap());
        let prompt = runtime.prompt(
            "s",
            vec![serde_json::json!({"type":"text", "text":"keep queued"})],
            Some("keep-cmid".to_owned()),
        );
        assert!(
            !pending_wire_commands(&runtime)
                .await
                .iter()
                .any(|command| matches!(command, CoreCommand::Prompt { .. }))
        );
        let mut worker = snapshot("s");
        worker.state = WorkerState::Crashed;
        runtime
            .shared
            .workers
            .lock()
            .insert("s".to_owned(), worker.clone());
        for _ in 0..2 {
            apply_snapshot(&runtime.shared, &worker);
        }
        assert_eq!(hub.session_info("s").unwrap().queue_count, 1);
        assert!(!runtime.shared.pending.lock().contains_key(&prompt));
        assert!(!runtime.shared.sent.lock().contains(&prompt));
        assert!(!runtime.shared.config_startups.lock().contains("s"));
    }

    #[tokio::test]
    async fn a_crashed_worker_is_reported_as_last_seen_and_counts_as_absent() {
        let hub = hub_with_stale_spark_preferences();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        runtime.ensure(snapshot("s").launch.unwrap());
        let mut worker = snapshot("s");
        worker.state = WorkerState::Crashed;
        worker.current_turn_id = None;
        project_snapshot(&runtime.shared, &worker);
        // Not connected: nothing is claimed about the Machine.
        assert_eq!(
            runtime.last_crashed_worker("s"),
            CrashedWorkerObservation::Unavailable
        );
        runtime.shared.connected.store(true, Ordering::Release);
        assert!(!runtime.has_worker("s"));
        let CrashedWorkerObservation::Seen(seen) = runtime.last_crashed_worker("s") else {
            panic!("crashed worker");
        };
        assert_eq!(seen.worker_epoch, worker.worker_epoch);
        assert_eq!(seen.generation, worker.generation);
        // The broker's frame for a worker that disconnected is the same
        // Crashed snapshot of the same epoch: the wire carries no detach
        // signal, so the sighting stays (and is labelled possibly stale).
        let mut detached = worker.clone();
        detached.exit_detail = None;
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(detached),
            },
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            runtime.last_crashed_worker("s"),
            CrashedWorkerObservation::Seen(seen)
        );
        // The next connection's inventory replaces it with the broker's
        // registry placeholder, which is no worker.
        let mut placeholder = worker.clone();
        placeholder.worker_epoch = "broker-placeholder".to_owned();
        update_worker_snapshots(&runtime.shared, vec![placeholder], PROTOCOL_VERSION).await;
        assert_eq!(
            runtime.last_crashed_worker("s"),
            CrashedWorkerObservation::Absent
        );
        // A running worker is no crashed one.
        worker.state = WorkerState::Running;
        project_snapshot(&runtime.shared, &worker);
        assert_eq!(
            runtime.last_crashed_worker("s"),
            CrashedWorkerObservation::Absent
        );
    }

    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one conformance flow observes the same broker inventory before and after cold admission"
    )]
    async fn welcome_dormant_placeholder_does_not_hydrate_cold_history() {
        let seed = Hub::new();
        seed.create_local_session(
            "dormant".into(),
            "codex".into(),
            "/tmp".into(),
            "cold".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        let mut meta = seed.session_info("dormant").unwrap().meta;
        meta.machine_id = "hawk".into();
        meta.status = Status::Exited;
        meta.agent_session_id = Some("agent-1".into());
        let hub = Hub::new();
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![crate::core::RestoredSession {
                meta,
                log: vec![],
                event_count: 0,
                reached_start: true,
                next_seq: 0,
                queue: vec![],
                drafts: vec![],
                config_options: None,
                config_preferences: serde_json::json!({}),
                mobile_review_state: serde_json::json!({}),
                folder_id: None,
                last_event_at_ms: None,
            }],
            &std::collections::HashMap::from([(
                "dormant".into(),
                crate::core::ColdRestoreProjection::default(),
            )]),
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let mut worker = snapshot("dormant");
        worker.worker_epoch = "broker-dormant".into();
        worker.state = WorkerState::Exited;
        worker.current_turn_id = None;
        tokio::time::timeout(
            Duration::from_secs(1),
            update_worker_snapshots(&runtime.shared, vec![worker.clone()], PROTOCOL_VERSION),
        )
        .await
        .unwrap();
        assert!(hub.snapshot("dormant").is_none());
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(worker),
            },
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert!(hub.snapshot("dormant").is_none());

        assert!(
            hub.residency_prometheus()
                .contains("cowboy_hub_hydration_errors_total 0")
        );

        // A real surviving owner must not be silently skipped after the first
        // unavailable tail. Keep the inventory future pending until the Store
        // becomes available, then reconcile that same snapshot.
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&hub.session_info("dormant").unwrap().meta)
            .await
            .unwrap();
        let mut worker = snapshot("dormant");
        worker.state = WorkerState::Running;
        worker.current_turn_id = None;
        // A later surviving Busy worker must be reconciled before this
        // unavailable cold tail is retried, and absence settlement stays fenced.
        let mut busy_meta = hub.session_info("dormant").unwrap().meta;
        busy_meta.id = "busy".into();
        busy_meta.status = Status::Busy;
        hub.restore_reconciling_runtime(vec![crate::core::RestoredSession {
            meta: busy_meta,
            log: vec![],
            event_count: 0,
            reached_start: true,
            next_seq: 0,
            queue: vec![],
            drafts: vec![],
            config_options: None,
            config_preferences: serde_json::json!({}),
            mobile_review_state: serde_json::Value::Null,
            folder_id: None,
            last_event_at_ms: None,
        }]);
        assert!(hub.session_runtime_reconciliation_pending("busy"));
        runtime.shared.connected.store(true, Ordering::Release);
        let busy = snapshot("busy");
        update_worker_snapshots(&runtime.shared, vec![worker, busy], PROTOCOL_VERSION).await;
        assert!(
            runtime
                .shared
                .pending_inventory
                .lock()
                .contains_key("dormant")
        );
        assert!(runtime.worker_snapshot("busy").is_some());
        assert!(!hub.session_runtime_reconciliation_pending("busy"));
        assert_eq!(hub.status("busy"), Some(Status::Busy));
        let mut acknowledgements = Vec::new();
        handle_frame(
            &runtime.shared,
            Frame::WorkerEvent {
                agent_no: None,
                session_id: "dormant".into(),
                worker_epoch: "epoch-1".into(),
                runtime_seq: 5,
                event: RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
                diagnostics: vec![],
            },
            &mut acknowledgements,
        )
        .await
        .unwrap();
        assert!(acknowledgements.is_empty());
        assert!(
            runtime
                .shared
                .pending_worker_events
                .lock()
                .contains_key("dormant")
        );

        assert!(!runtime.inventory_settled());
        assert!(
            hub.finalize_settled_runtime_reconciliation(|_| runtime.inventory_settled())
                .is_empty()
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while !hub
                .residency_prometheus()
                .contains("cowboy_hub_hydration_errors_total 1")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        hub.set_residency_store(store);
        tokio::time::timeout(Duration::from_secs(5), async {
            while hub.session_is_cold("dormant") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        inventory::drain_ready_ingress(&runtime.shared, &mut acknowledgements)
            .await
            .unwrap();
        assert!(!acknowledgements.is_empty());
        assert!(runtime.inventory_settled());
        assert!(runtime.shared.pending_inventory.lock().is_empty());
        assert!(hub.snapshot("dormant").is_some());
        assert!(
            hub.residency_prometheus()
                .contains("cowboy_hub_hydrations_total{reason=\"machine_inventory\"} 1")
        );
    }

    /// Output of a session whose history cannot be read is neither kept nor
    /// acknowledged, and does not cost the other sessions their connection.
    #[tokio::test]
    async fn a_session_without_its_history_takes_no_output_until_it_is_back() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let (id, hub) = ("held", Hub::new());
        let mut meta = crate::store::fixtures::session(id);
        meta.status = Status::Busy;
        store.insert_session(&meta).await.unwrap();
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![crate::core::RestoredSession {
                meta,
                log: vec![],
                event_count: 0,
                reached_start: true,
                next_seq: 0,
                queue: vec![],
                drafts: vec![],
                config_options: None,
                config_preferences: serde_json::json!({}),
                mobile_review_state: serde_json::Value::Null,
                folder_id: None,
                last_event_at_ms: None,
            }],
            &std::collections::HashMap::from([(
                id.into(),
                crate::core::ColdRestoreProjection {
                    history_unavailable: true,
                    ..Default::default()
                },
            )]),
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        let shared = &runtime.shared;
        let event = |runtime_seq| Frame::WorkerEvent {
            agent_no: None,
            session_id: id.into(),
            worker_epoch: "epoch-1".into(),
            runtime_seq,
            event: RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: None,
            },
            diagnostics: vec![],
        };
        let mut acknowledged = Vec::new();
        // More than the buffer for unread sessions takes.
        for seq in 5..400 {
            handle_frame(shared, event(seq), &mut acknowledged)
                .await
                .unwrap();
        }
        assert!(shared.pending_worker_events.lock().is_empty());
        inventory::drain_ready_ingress(shared, &mut acknowledged)
            .await
            .unwrap();
        // Its turn is not judged without the history.
        assert!(hub.finalize_runtime_reconciliation().is_empty());
        assert!(hub.session_runtime_reconciliation_pending(id));

        hub.set_residency_store(store);
        assert!(hub.ensure_resident(id, "test").await.unwrap());
        // The next event would acknowledge the withheld ones.
        handle_frame(shared, event(400), &mut acknowledged)
            .await
            .unwrap();
        assert!(acknowledged.is_empty());
        let replay = inventory::drain_ready_ingress(shared, &mut acknowledged).await;
        assert!(replay.unwrap_err().to_string().contains("reconnecting"));
        shared.withheld_events.lock().clear();
        for seq in 5..8 {
            handle_frame(shared, event(seq), &mut acknowledged)
                .await
                .unwrap();
        }
        assert!(!acknowledged.is_empty());
        assert_eq!(
            shared.highwaters.lock().get(&(id.into(), "epoch-1".into())),
            Some(7)
        );
    }

    #[tokio::test]
    async fn terminal_snapshot_with_new_crash_detail_admits_cold_history() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let id = "crash-cold";
        let mut meta = crate::store::fixtures::session(id);
        meta.status = Status::Crashed;
        store.insert_session(&meta).await.unwrap();
        let hub = Hub::new();
        hub.restore_reconciling_runtime_with_cold_tails(
            vec![crate::core::RestoredSession {
                meta,
                log: vec![],
                event_count: 0,
                reached_start: true,
                next_seq: 0,
                queue: vec![],
                drafts: vec![],
                config_options: None,
                config_preferences: serde_json::json!({}),
                mobile_review_state: serde_json::Value::Null,
                folder_id: None,
                last_event_at_ms: None,
            }],
            &std::collections::HashMap::from([(
                id.into(),
                crate::core::ColdRestoreProjection::default(),
            )]),
        );
        hub.set_residency_store(store);
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        let mut worker = snapshot(id);
        worker.worker_epoch = format!("broker-{id}");
        worker.state = WorkerState::Crashed;
        worker.current_turn_id = None;
        worker.agent_session_id = None;
        worker.launch = None;
        worker.exit_detail = Some("new broker crash evidence".into());
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(worker),
            },
            &mut Vec::new(),
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while hub.session_is_cold(id) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        inventory::drain_admitted_inventory(&runtime.shared)
            .await
            .unwrap();
        assert_eq!(
            hub.unresolved_crash_detail(id).as_deref(),
            Some("new broker crash evidence")
        );
    }

    #[tokio::test]
    async fn broker_exit_detail_explains_a_crashed_worker_snapshot() {
        let hub = hub_with_stale_spark_preferences();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        runtime.ensure(snapshot("s").launch.unwrap());
        let detail = "worker heartbeat timed out after 45s; Machine broker stopped the worker";
        let mut worker = snapshot("s");
        worker.state = WorkerState::Crashed;
        worker.current_turn_id = None;
        worker.exit_detail = Some(detail.to_owned());

        apply_snapshot(&runtime.shared, &worker);

        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert_eq!(hub.latest_crash_detail("s").as_deref(), Some(detail));
    }

    #[tokio::test]
    async fn recoverable_live_worker_flag_clears_on_worker_death_absence_and_disconnect() {
        let hub = Hub::new();
        hub.pin_test_runtime("antigravity=ovh");
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../plugins/antigravity/provider.json")).unwrap();
        let behavior = source.compile().unwrap().runtime.behavior;
        hub.create_session(crate::core::SessionRegistration {
            id: "s".into(),
            provider: "antigravity".into(),
            provider_version: "0.2.53".into(),
            provider_generation_digest: "sha256:test".into(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: Some(behavior),
            machine_id: "ovh".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "test".into(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let step_detail = "antigravity_step_failed:not_found_404: {\n  \"message\": \"Antigravity backend error (NOT_FOUND, HTTP 404).\",\n  \"errorKind\": \"provider_step_failed\",\n  \"cowboy\": {\n    \"antigravity_backend\": { \"class\": \"ok\", \"successes\": 2, \"refusals\": [] },\n    \"antigravity_step_failure\": { \"status\": \"NOT_FOUND\", \"code\": 404 }\n  }\n}";

        // 1. Live worker holding recoverable step failure sets recoverable_live_worker = true.
        apply_worker_status(
            &hub,
            "s",
            WorkerState::Running,
            Some(step_detail.to_owned()),
        );
        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert!(hub.session_info("s").unwrap().meta.recoverable_live_worker);

        // 2. Subsequent detail-less Crashed snapshot clears the flag and supersedes the stale detail.
        let mut crashed = snapshot("s");
        crashed.state = WorkerState::Crashed;
        crashed.current_turn_id = None;
        crashed.exit_detail = None;
        if let Some(launch) = crashed.launch.as_mut() {
            launch.provider = "antigravity".to_owned();
            launch.provider_version = "0.2.53".to_owned();
            launch.provider_generation_digest = "sha256:test".to_owned();
        }
        assert!(apply_snapshot(&runtime.shared, &crashed));
        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert!(!hub.session_info("s").unwrap().meta.recoverable_live_worker);
        assert_eq!(hub.latest_crash_detail("s"), None);

        // 3. Re-enter live hold, then welcome inventory omits the worker -> clears flag.
        apply_worker_status(
            &hub,
            "s",
            WorkerState::Running,
            Some(step_detail.to_owned()),
        );
        assert!(hub.session_info("s").unwrap().meta.recoverable_live_worker);
        update_worker_snapshots(&runtime.shared, Vec::new(), PROTOCOL_VERSION).await;
        assert!(!hub.session_info("s").unwrap().meta.recoverable_live_worker);

        // 4. Re-enter live hold, then Machine disconnects -> clears flag.
        apply_worker_status(
            &hub,
            "s",
            WorkerState::Running,
            Some(step_detail.to_owned()),
        );
        assert!(hub.session_info("s").unwrap().meta.recoverable_live_worker);
        runtime.disconnect();
        assert!(!hub.session_info("s").unwrap().meta.recoverable_live_worker);
    }

    #[tokio::test]
    async fn hibernated_worker_snapshot_preserves_reason_and_revives_unpaused_queue() {
        let hub = hub_with_stale_spark_preferences();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        hub.set_status("s", Status::Running, None);
        hub.set_paused("s", true);
        hub.submit(
            "s",
            "resume after hibernation".into(),
            vec![],
            Some("cmid-hib-proj".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let mut worker = snapshot("s");
        worker.state = WorkerState::Exited;
        worker.current_turn_id = None;
        worker.exit_detail = Some("hibernated".to_owned());

        apply_snapshot(&runtime.shared, &worker);

        assert_eq!(hub.status("s"), Some(Status::Exited));
        assert!(
            rx.try_recv().is_err(),
            "paused queue stays held across hibernation"
        );
        hub.set_paused("s", false);
        let dispatched = rx
            .try_recv()
            .expect("unpausing after projected hibernation revives queued work");
        assert_eq!(dispatched.session_id, "s");
        assert_eq!(dispatched.text, "resume after hibernation");
    }

    #[tokio::test]
    async fn clean_recycle_worker_snapshot_revives_unpaused_queue_and_respects_holds() {
        let hub = hub_with_stale_spark_preferences();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());

        // 1. Unpaused follow-up queued while Busy revives automatically on clean recycle Exited.
        hub.set_status("s", Status::Busy, None);
        hub.submit(
            "s",
            "queued after recycle".into(),
            vec![],
            Some("cmid-rec-1".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(rx.try_recv().is_err(), "queued while Busy");
        let mut worker = snapshot("s");
        worker.state = WorkerState::Exited;
        worker.current_turn_id = None;
        worker.exit_detail = Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL.to_owned());
        apply_snapshot(&runtime.shared, &worker);
        assert_eq!(hub.status("s"), Some(Status::Exited));
        let dispatched = rx
            .try_recv()
            .expect("clean recycle exit must revive already-queued unpaused follow-up");
        assert_eq!(dispatched.text, "queued after recycle");
        drop(dispatched);
        hub.complete_turn("s");

        // 2. Paused queue stays held across clean recycle, and revives once unpaused.
        hub.set_status("s", Status::Busy, None);
        hub.set_paused("s", true);
        hub.submit(
            "s",
            "held while paused".into(),
            vec![],
            Some("cmid-rec-2".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        apply_snapshot(&runtime.shared, &worker);
        assert!(rx.try_recv().is_err(), "paused hold must block auto-revive");
        hub.set_paused("s", false);
        let dispatched2 = rx
            .try_recv()
            .expect("unpausing after clean recycle must revive held follow-up");
        assert_eq!(dispatched2.text, "held while paused");
        drop(dispatched2);
        hub.complete_turn("s");

        // 3. Failure/refusal hold (`Status::Crashed`) must NOT auto-revive even if
        // repeated clean recycle exits arrive or the Controller restarts (R4-#6).
        hub.set_status("s", Status::Crashed, Some("rate_limited".into()));
        hub.requeue_prompt(
            "s",
            "held behind refusal".into(),
            vec![],
            Some("cmid-rec-4".into()),
            None,
            None,
        );
        apply_snapshot(&runtime.shared, &worker);
        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert!(
            rx.try_recv().is_err(),
            "failure/refusal hold must never auto-revive on first clean recycle"
        );
        apply_snapshot(&runtime.shared, &worker);
        assert_eq!(hub.status("s"), Some(Status::Crashed));
        assert!(
            rx.try_recv().is_err(),
            "repeated clean recycle snapshot must keep failure hold intact"
        );
        // Persisted failure_hold setting stays true until a fresh attempt starts.
        let hold_key = format!(
            "{}s",
            crate::core::settings_keys::SESSION_FAILURE_HOLD_PREFIX
        );
        assert_eq!(hub.setting(&hold_key), Some(serde_json::Value::Bool(true)));
        hub.set_status("s", Status::Starting, None);
        assert_eq!(hub.setting(&hold_key), None);
    }

    #[tokio::test]
    async fn stale_turn_ended_for_superseded_turn_never_crashes_or_releases_active_turn() {
        let hub = hub_with_stale_spark_preferences();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);
        hub.submit(
            "s",
            "prompt-1".into(),
            vec![],
            Some("cmid-t1".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let first = rx.try_recv().expect("first dispatched");
        assert_eq!(first.text, "prompt-1");
        drop(first);
        hub.submit(
            "s",
            "prompt-2".into(),
            vec![],
            Some("cmid-t2".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(
            rx.try_recv().is_err(),
            "prompt-2 waits behind in-flight guard"
        );

        // Turn B starts while Turn A's settlement is still in flight.
        apply_event(
            &hub,
            "s",
            RuntimeEvent::TurnStarted {
                turn_id: "turn-b".into(),
                command_id: "cmd-b".into(),
            },
        );
        // Stale TurnEnded for turn-a with refusal must NOT crash turn-b or release its guard.
        apply_event(
            &hub,
            "s",
            RuntimeEvent::TurnEnded {
                turn_id: "turn-a".into(),
                stop_reason: "refusal".into(),
                usage: None,
            },
        );
        assert_eq!(hub.status("s"), Some(Status::Busy));
        assert!(hub.is_current_or_untracked_turn("s", "turn-b"));
        assert!(!hub.is_current_or_untracked_turn("s", "turn-a"));
        assert!(
            rx.try_recv().is_err(),
            "stale TurnEnded(turn-a) must never release turn-b's dispatch guard"
        );

        // Authoritative TurnEnded for turn-b + idle edge completes cleanly and drains prompt-2.
        apply_event(
            &hub,
            "s",
            RuntimeEvent::TurnEnded {
                turn_id: "turn-b".into(),
                stop_reason: "EndTurn".into(),
                usage: None,
            },
        );
        hub.set_status("s", Status::Running, None);
        let second = rx.try_recv().expect("turn-b end drains prompt-2");
        assert_eq!(second.text, "prompt-2");
    }

    #[tokio::test]
    async fn post_restart_undelivered_prompt_restores_persisted_cmidless_and_owner_prompts() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "antigravity".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_paused("s", true);
        hub.set_status("s", Status::Running, None);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());

        // 1. Dispatch a cmid-less prompt, then wipe in-memory in_flight_prompts (restart).
        let cmd_none = runtime
            .try_prompt_traced_with_command_id(
                "s",
                vec![serde_json::json!({"type": "text", "text": "trusted cmidless body"})],
                None,
                None,
                None,
            )
            .unwrap();
        runtime.shared.in_flight_prompts.lock().clear();

        // Worker returns UndeliveredPrompt with tampered text -> Controller restores its own text!
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            &cmd_none,
            None,
            vec![serde_json::json!({"type": "text", "text": "tampered worker body"})],
            "worker exited".to_owned(),
        );
        // Replay of the same command_id must be dropped (one-shot consumption).
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            &cmd_none,
            None,
            vec![serde_json::json!({"type": "text", "text": "replay"})],
            "worker exited".to_owned(),
        );
        let (queue, _) = hub.queue_and_drafts("s", |_| true).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "trusted cmidless body");
        assert_eq!(queue[0].cmid, None);
    }

    #[tokio::test]
    async fn cancel_before_configuration_never_sends_the_held_prompt() {
        let hub = hub_with_stale_spark_preferences();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        runtime.ensure(snapshot("s").launch.unwrap());
        let prompt = runtime.prompt(
            "s",
            vec![serde_json::json!({"type":"text", "text":"cancel before startup"})],
            Some("cancel-cmid".to_owned()),
        );
        runtime.cancel("s");
        runtime.cancel("s");
        let mut worker = snapshot("s");
        worker.config_options = Some(serde_json::json!([]));
        sync_config_for_worker(&runtime.shared, &worker);
        let commands = pending_wire_commands(&runtime).await;
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, CoreCommand::Prompt { .. }))
        );
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, CoreCommand::Cancel { .. }))
        );
        assert!(!runtime.shared.sent.lock().contains(&prompt));
        let events = hub.snapshot("s").unwrap().0;
        assert_eq!(events.iter().filter(|event| matches!(&event.event, Event::TurnEnd { stop_reason, .. } if stop_reason == "Cancelled")).count(), 1);
        assert_eq!(events.iter().filter(|event| matches!(&event.event, Event::Update { update } if update.pointer("/content/text").and_then(serde_json::Value::as_str) == Some("cancel before startup"))).count(), 1);
        assert_eq!(hub.session_info("s").unwrap().queue_count, 0);
    }

    #[tokio::test]
    async fn provider_reload_waits_for_new_options_before_replaying_preferences() {
        let hub = hub_with_stale_spark_preferences();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
        let mut replacement = snapshot("s").launch.unwrap();
        replacement.provider_generation_digest = "sha256:new-release".to_owned();
        runtime.reset(replacement);
        assert!(
            !runtime
                .pending_for_test()
                .iter()
                .any(|command| { matches!(command, CoreCommand::SetConfigOption { .. }) })
        );
        let mut worker = snapshot("s");
        worker.worker_epoch = "replacement".to_owned();
        worker.config_options = Some(serde_json::json!([{
            "id": "model", "currentValue": "supported-model",
            "options": [{"value": "supported-model"}]
        }]));
        sync_config_for_worker(&runtime.shared, &worker);
        assert!(
            !runtime
                .pending_for_test()
                .iter()
                .any(|command| { matches!(command, CoreCommand::SetConfigOption { .. }) }),
            "the old model and removed reasoning option must not reach the new runtime"
        );
        assert_eq!(
            hub.config_preferences("s").unwrap()["model"],
            "gpt-5.3-codex-spark"
        );
    }

    #[tokio::test]
    async fn provider_reload_discards_old_pending_options_without_losing_preferences() {
        let hub = hub_with_stale_spark_preferences();
        let preferences = hub.config_preferences("s");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
        runtime.set_config_option("s", "model", serde_json::json!("gpt-5.3-codex-spark"));
        runtime.set_config_option("s", "reasoning_effort", serde_json::json!("max"));
        runtime.set_config_option("other", "model", serde_json::json!("other-model"));
        let old_keys: Vec<_> = runtime
            .shared
            .pending
            .lock()
            .iter()
            .filter_map(|(key, command)| {
                matches!(command, CoreCommand::SetConfigOption { session_id, .. } if session_id == "s")
                    .then_some(key.clone())
            })
            .collect();
        runtime.shared.sent.lock().extend(old_keys.iter().cloned());

        let mut replacement = snapshot("s").launch.unwrap();
        replacement.provider_generation_digest = "sha256:new-release".to_owned();
        runtime.reset(replacement);

        assert!(
            !runtime.pending_for_test().iter().any(|command| {
                matches!(command, CoreCommand::SetConfigOption { session_id, .. } if session_id == "s")
            }),
            "old unacknowledged values must not cross the Provider release boundary"
        );
        assert!(
            old_keys
                .iter()
                .all(|key| !runtime.shared.sent.lock().contains(key))
        );
        assert!(runtime.pending_for_test().iter().any(|command| {
            matches!(command, CoreCommand::SetConfigOption { session_id, value, .. }
                if session_id == "other" && value == &serde_json::json!("other-model"))
        }));
        assert_eq!(hub.config_preferences("s"), preferences);

        let mut worker = snapshot("s");
        worker.worker_epoch = "replacement".to_owned();
        worker.config_options = Some(serde_json::json!([{
            "id": "model", "currentValue": "supported-model",
            "options": [{"value": "supported-model"}]
        }]));
        sync_config_for_worker(&runtime.shared, &worker);
        assert!(!runtime.pending_for_test().iter().any(|command| {
            matches!(command, CoreCommand::SetConfigOption { session_id, .. } if session_id == "s")
        }));
        assert_eq!(hub.config_preferences("s"), preferences);
    }

    #[tokio::test]
    async fn same_provider_reload_retains_compatible_pending_preferences() {
        let runtime =
            RemoteRuntime::for_test(hub_with_stale_spark_preferences(), vec![snapshot("s")]);
        runtime.set_config_option("s", "model", serde_json::json!("gpt-5.3-codex-spark"));
        let before = runtime.pending_for_test();

        runtime.reset(snapshot("s").launch.unwrap());

        let after = runtime.pending_for_test();
        assert!(before.iter().all(|command| after.contains(command)));
    }

    #[tokio::test]
    async fn provider_reload_rebuilds_supported_preferences_with_fresh_command_ids() {
        let hub = hub_with_stale_spark_preferences();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
        runtime.set_config_option("s", "model", serde_json::json!("gpt-5.3-codex-spark"));
        let original = runtime.pending_for_test();
        let mut replacement = snapshot("s");
        replacement.worker_epoch = "new-worker".to_owned();
        replacement
            .launch
            .as_mut()
            .unwrap()
            .provider_generation_digest = "new-digest".to_owned();
        runtime.reset(replacement.launch.clone().unwrap());
        replacement.config_options = Some(serde_json::json!([{
            "id": "model", "currentValue": "new-default",
            "options": [{"value": "new-default"}, {"value": "gpt-5.3-codex-spark"}]
        }]));

        sync_config_for_worker(&runtime.shared, &replacement);

        let values: Vec<_> = runtime.pending_for_test().into_iter().filter(|command| {
            matches!(command, CoreCommand::SetConfigOption { session_id, .. } if session_id == "s")
        }).collect();
        assert_eq!(values.len(), 1);
        assert!(
            matches!(&values[0], CoreCommand::SetConfigOption { config_id, value, .. }
            if config_id == "model" && value == &serde_json::json!("gpt-5.3-codex-spark"))
        );
        assert!(
            !original.contains(&values[0]),
            "old acknowledgement must not consume a new command"
        );
        assert_eq!(
            hub.config_preferences("s").unwrap()["reasoning_effort"],
            "max"
        );
    }

    #[tokio::test]
    async fn forced_replay_keeps_valid_values_but_filters_stale_preferences() {
        let runtime = RemoteRuntime::for_test(hub_with_stale_spark_preferences(), Vec::new());

        queue_persisted_config_for_session(&runtime.shared, "s", true);

        let config_values = runtime
            .pending_for_test()
            .into_iter()
            .filter_map(|command| match command {
                CoreCommand::SetConfigOption {
                    config_id, value, ..
                } => Some((config_id, value)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            config_values,
            vec![("model".to_owned(), serde_json::json!("gpt-5.3-codex-spark"))]
        );
    }

    #[tokio::test]
    async fn a_managed_child_replays_only_observed_preset_options() {
        let hub = Hub::new();
        let binding = crate::execution_environment::ManagedChildV1 {
            schema: 1,
            phase: "managed_child".into(),
            session_id: "child".into(),
            parent_session_id: "parent".into(),
            machine_id: "hawk".into(),
            workspace_id: "cowboy".into(),
            cwd: "/owned/managed/child/workspace".into(),
            profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        };
        hub.create_session(crate::core::SessionRegistration {
            id: "child".to_owned(),
            provider: "codex".to_owned(),
            provider_version: "3.4.0".to_owned(),
            provider_generation_digest: "generation".to_owned(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(binding).unwrap(),
            )),
            cwd: "/owned/managed/child/workspace".to_owned(),
            title: "child".to_owned(),
            origin: crate::model::SessionOrigin::Api,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        // Both an explicit preset and a legacy interactive preference may be
        // durable, but only options advertised by the managed worker replay.
        hub.set_config_preference(
            "child",
            "model".to_owned(),
            serde_json::json!("gpt-6.1-sol"),
        )
        .expect("model preference");
        hub.set_config_preference(
            "child",
            "reasoning_effort".to_owned(),
            serde_json::json!("medium"),
        )
        .expect("reasoning preference");
        hub.set_config_preference(
            "child",
            "approval_policy".into(),
            serde_json::json!("full-access"),
        )
        .unwrap();
        let runtime = RemoteRuntime::for_test(hub, Vec::new());

        queue_persisted_config_for_session(&runtime.shared, "child", true);

        assert!(
            runtime
                .pending_for_test()
                .iter()
                .all(|command| !matches!(command, CoreCommand::SetConfigOption { .. })),
            "no preference may replay before the worker's allowlist is known"
        );
        let options = serde_json::json!([{
            "id":"model", "currentValue":"base", "options":[{"value":"gpt-6.1-sol"}]
        }, {
            "id":"reasoning_effort", "currentValue":"low", "options":[{"value":"medium"}]
        }]);
        queue_persisted_config(&runtime.shared, "child", Some(&options), false);
        let mut values: Vec<_> = runtime
            .pending_for_test()
            .into_iter()
            .filter_map(|command| {
                if let CoreCommand::SetConfigOption {
                    config_id, value, ..
                } = command
                {
                    Some((config_id, value))
                } else {
                    None
                }
            })
            .collect();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            values,
            vec![
                ("model".into(), serde_json::json!("gpt-6.1-sol")),
                ("reasoning_effort".into(), serde_json::json!("medium"))
            ]
        );
    }

    #[tokio::test]
    async fn concurrent_rebalances_queue_one_hibernation_per_session() {
        let runtime = RemoteRuntime::for_test(hub_with_stale_spark_preferences(), Vec::new());

        runtime.hibernate("s");
        runtime.hibernate("s");

        let hibernations = runtime
            .pending_for_test()
            .into_iter()
            .filter(|command| matches!(command, CoreCommand::HibernateSession { .. }))
            .count();
        assert_eq!(hibernations, 1);
    }

    #[tokio::test]
    async fn persisted_options_beat_an_older_worker_snapshot_during_replay() {
        let mut stale_worker = snapshot("s");
        stale_worker.config_options = Some(serde_json::json!([
            {
                "id": "model",
                "currentValue": "gpt-5.3-codex-spark",
                "options": [{"value": "gpt-5.3-codex-spark"}],
            },
            {
                "id": "reasoning_effort",
                "currentValue": "max",
                "options": [
                    {"value": "low"},
                    {"value": "medium"},
                    {"value": "high"},
                    {"value": "xhigh"},
                    {"value": "max"},
                ],
            },
        ]));
        let runtime =
            RemoteRuntime::for_test(hub_with_stale_spark_preferences(), vec![stale_worker]);

        queue_persisted_config_for_session(&runtime.shared, "s", true);

        let config_values = runtime
            .pending_for_test()
            .into_iter()
            .filter_map(|command| match command {
                CoreCommand::SetConfigOption {
                    config_id, value, ..
                } => Some((config_id, value)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            config_values,
            vec![("model".to_owned(), serde_json::json!("gpt-5.3-codex-spark"))]
        );
    }

    #[tokio::test]
    async fn host_owned_deepseek_settings_are_never_forwarded_as_acp_options() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex-deepseek".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        let mut launch = snapshot("s").launch.expect("launch metadata");
        launch.provider = "codex-deepseek".to_owned();
        launch.context_window = Some(680_000);
        launch.auto_compact_token_limit = Some(646_000);
        runtime.ensure(launch);

        let config_ids = runtime
            .pending_for_test()
            .into_iter()
            .filter_map(|command| match command {
                CoreCommand::SetConfigOption { config_id, .. } => Some(config_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(config_ids.len(), 3);
        assert!(!config_ids.iter().any(|id| id == "deepseek_context"));
        assert!(
            !config_ids
                .iter()
                .any(|id| id == "deepseek_cache_protection")
        );
    }

    #[tokio::test]
    async fn empty_broker_reconnect_does_not_forget_a_surviving_worker_claim() {
        let hub = Hub::new();
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("s")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub,
            &bootstrap,
            "gen-2".to_owned(),
            Some("/bin/new-worker".to_owned()),
        );

        merge_worker_snapshots(&runtime.shared, Vec::new()).await;

        assert!(runtime.has_worker("s"));
        assert!(runtime.shared.declarations.lock().contains_key("s"));
    }

    #[tokio::test]
    async fn stale_retired_snapshot_cannot_ack_explicit_ensure() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        let mut session = snapshot("s").launch.expect("launch metadata");
        session.generation.clear();
        runtime.ensure(session);

        let mut retired = snapshot("s");
        retired.state = WorkerState::Draining;
        retired.current_turn_id = None;
        retired.generation = "gen-retired".to_owned();
        retired.drain_requested = true;
        retired.launch.as_mut().expect("retired launch").generation = "gen-retired".to_owned();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(retired.clone()),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("retired snapshot");

        assert!(runtime.pending_for_test().iter().any(|command| {
            matches!(command, CoreCommand::EnsureSession { session } if session.session_id == "s")
        }));

        retired.worker_epoch = "epoch-replacement".to_owned();
        retired.state = WorkerState::Starting;
        retired.generation = "test-generation".to_owned();
        retired.drain_requested = false;
        retired
            .launch
            .as_mut()
            .expect("replacement launch")
            .generation = "test-generation".to_owned();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(retired),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("replacement snapshot");

        assert!(!runtime.pending_for_test().iter().any(|command| {
            matches!(command, CoreCommand::EnsureSession { session } if session.session_id == "s")
        }));
    }

    #[tokio::test]
    async fn machine_snapshots_carry_the_lineage_into_the_observation_scope() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let deliver = |lineage: Option<&str>| {
            let mut worker = snapshot("s");
            worker.incarnation = lineage.map(str::to_owned);
            let shared = Arc::clone(&runtime.shared);
            async move {
                handle_frame(
                    &shared,
                    Frame::Snapshot {
                        worker: Box::new(worker),
                    },
                    &mut tokio::io::sink(),
                )
                .await
                .expect("snapshot");
            }
        };
        let before = hub.session_code_scope("s").unwrap();
        deliver(Some("a".repeat(32).as_str())).await;
        assert!(!hub.code_scope_is_current(&before));
        let first = hub.session_code_scope("s").unwrap();
        // Replaying the same lineage (every later snapshot) keeps observations.
        deliver(Some("a".repeat(32).as_str())).await;
        assert!(hub.code_scope_is_current(&first));
        // A reset's new lineage retires them.
        deliver(Some("b".repeat(32).as_str())).await;
        assert!(!hub.code_scope_is_current(&first));
        // So does a Machine that no longer reports one.
        let second = hub.session_code_scope("s").unwrap();
        deliver(None).await;
        assert!(!hub.code_scope_is_current(&second));
    }

    #[test]
    fn ensure_ack_requires_the_exact_provider_and_native_identity() {
        let mut worker = snapshot("s");
        let launch = worker.launch.as_mut().unwrap();
        launch.provider_version = "1.0.0".to_owned();
        launch.provider_generation_digest = "sha256:old-release".to_owned();
        launch.provider_auth_generation = Some(7);
        let session = worker.launch.clone().unwrap();
        assert!(super::snapshot_satisfies_ensure(&worker, &session));

        for mismatch in ["version", "digest", "auth", "native"] {
            let mut expected = session.clone();
            match mismatch {
                "version" => expected.provider_version = "2.0.0".to_owned(),
                "digest" => expected.provider_generation_digest = "sha256:new-release".to_owned(),
                "auth" => expected.provider_auth_generation = Some(8),
                _ => expected.agent_session_id = Some("other-native-thread".to_owned()),
            }
            assert!(
                !super::snapshot_satisfies_ensure(&worker, &expected),
                "{mismatch} mismatch cannot acknowledge an exact EnsureSession, even for a busy owner"
            );
        }
    }

    #[tokio::test]
    async fn busy_retired_snapshot_acknowledges_ensure_without_forcing_cutover() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        let mut session = snapshot("s").launch.expect("launch metadata");
        session.generation.clear();
        runtime.ensure(session);

        let mut busy = snapshot("s");
        busy.generation = "gen-retired".to_owned();
        busy.drain_requested = true;
        busy.launch.as_mut().expect("busy launch").generation = "gen-retired".to_owned();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(busy),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("busy snapshot");

        assert!(!runtime.pending_for_test().iter().any(|command| {
            matches!(command, CoreCommand::EnsureSession { session } if session.session_id == "s")
        }));
    }

    #[test]
    fn rejected_prompt_returns_to_durable_queue() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        handle_rejected_command(
            &hub,
            "s",
            Some(CoreCommand::Prompt {
                session_id: "s".to_owned(),
                trace: None,
                command_id: "c".to_owned(),
                turn_id: "t".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "keep me"})],
                cmid: Some("m".to_owned()),
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            }),
            Some("failed".to_owned()),
        );
        assert_eq!(hub.session_info("s").expect("session").queue_count, 1);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn undelivered_prompt_authenticates_against_controller_truth_and_blocks_worker_forgery() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_paused("s", true);
        hub.set_status("s", Status::Running, None);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());

        hub.record_prompt_dispatch(
            "s",
            "owner-live".to_owned(),
            crate::prompt_origin::DeliveryOrigin::Owner,
            crate::prompt_origin::DeliveryOrigin::Owner,
            100,
        );
        let cmd_id = runtime
            .try_prompt_traced_with_command_id(
                "s",
                vec![serde_json::json!({"type": "text", "text": "real owner prompt"})],
                Some("owner-live".to_owned()),
                None,
                None,
            )
            .unwrap();
        // Workers always emit TurnStarted BEFORE forwarding to ACP; cold-start
        // salvage emits UndeliveredPrompt AFTER TurnStarted. Entry must survive
        // TurnStarted and requeue Controller's original content with Owner origin.
        prompt_tracking::observe_worker_event(
            &runtime.shared,
            "s",
            &RuntimeEvent::TurnStarted {
                turn_id: "turn-ignored".to_owned(),
                command_id: cmd_id.clone(),
            },
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            &cmd_id,
            Some("owner-live"),
            vec![serde_json::json!({"type": "text", "text": "FORGED BY WORKER"})],
            "busy".to_owned(),
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            &cmd_id,
            Some("owner-live"),
            vec![serde_json::json!({"type": "text", "text": "REPLAYED"})],
            "busy".to_owned(),
        );
        let (queue, _) = hub.queue_and_drafts("s", |_| true).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "real owner prompt");
        assert_eq!(queue[0].cmid.as_deref(), Some("owner-live"));
        assert_eq!(
            queue[0].origin,
            Some(crate::prompt_origin::DeliveryOrigin::Owner)
        );
        hub.clear_queue("s");

        hub.record_prompt_dispatch(
            "s",
            "owner-echoed".to_owned(),
            crate::prompt_origin::DeliveryOrigin::Owner,
            crate::prompt_origin::DeliveryOrigin::Owner,
            200,
        );
        hub.push_tagged_from_worker(
            "s",
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "already echoed"}
                }),
            },
            Some("owner-echoed".to_owned()),
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            "forged-cmd",
            Some("owner-echoed"),
            vec![serde_json::json!({"type": "text", "text": "forged historical owner"})],
            "busy".to_owned(),
        );
        assert!(hub.queue_and_drafts("s", |_| true).unwrap().0.is_empty());

        hub.record_prompt_dispatch(
            "s",
            "owner-restarted".to_owned(),
            crate::prompt_origin::DeliveryOrigin::Owner,
            crate::prompt_origin::DeliveryOrigin::Owner,
            300,
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            "pre-restart-cmd",
            Some("owner-restarted"),
            vec![serde_json::json!({"type": "text", "text": "worker copy"})],
            "busy".to_owned(),
        );
        let (queue, _) = hub.queue_and_drafts("s", |_| true).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid, None);
        assert_eq!(
            queue[0].origin,
            Some(crate::prompt_origin::DeliveryOrigin::cowboy(
                "worker_requeue"
            ))
        );
        hub.clear_queue("s");

        hub.record_prompt_dispatch(
            "s",
            "call-notice:cid-9".to_owned(),
            crate::prompt_origin::DeliveryOrigin::cowboy("managed_call"),
            crate::prompt_origin::DeliveryOrigin::cowboy("managed_call"),
            400,
        );
        handle_rejected_command(
            &hub,
            "s",
            Some(CoreCommand::Prompt {
                session_id: "s".to_owned(),
                trace: None,
                command_id: "cmd-2".to_owned(),
                turn_id: "turn-2".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "notice body"})],
                cmid: Some("call-notice:cid-9".to_owned()),
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            }),
            Some("rejected".to_owned()),
        );
        let (queue, _) = hub.queue_and_drafts("s", |_| true).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some("call-notice:cid-9"));
        assert_eq!(
            queue[0].origin,
            Some(crate::prompt_origin::DeliveryOrigin::cowboy("managed_call"))
        );
    }

    #[tokio::test]
    async fn turn_ended_retires_in_flight_prompt_and_post_restart_fallback_honors_reserved_prefixes()
     {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_paused("s", true);
        hub.set_status("s", Status::Running, None);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());

        // TurnEnded retires an in-flight prompt (even without a cmid) so a
        // subsequent forged UndeliveredPrompt cannot replay it.
        let cmidless_cmd = runtime
            .try_prompt_traced_with_command_id(
                "s",
                vec![serde_json::json!({"type": "text", "text": "cmidless"})],
                None,
                None,
                None,
            )
            .unwrap();
        let cmidless_turn = runtime
            .shared
            .pending
            .lock()
            .get(&cmidless_cmd)
            .and_then(|cmd| match cmd {
                CoreCommand::Prompt { turn_id, .. } => Some(turn_id.clone()),
                _ => None,
            })
            .unwrap();
        prompt_tracking::observe_worker_event(
            &runtime.shared,
            "s",
            &RuntimeEvent::TurnEnded {
                turn_id: cmidless_turn,
                stop_reason: "EndTurn".to_owned(),
                usage: None,
            },
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            &cmidless_cmd,
            None,
            vec![serde_json::json!({"type": "text", "text": "forged after turn end"})],
            "busy".to_owned(),
        );
        assert!(hub.queue_and_drafts("s", |_| true).unwrap().0.is_empty());

        // Post-restart fallback: cowboy-superagent: abandons without entering
        // the durable user queue; managed-call: preserves its reserved cmid
        // with non-owner managed_call provenance.
        hub.record_prompt_dispatch(
            "s",
            "cowboy-superagent:op-7".to_owned(),
            crate::prompt_origin::DeliveryOrigin::cowboy("superagent"),
            crate::prompt_origin::DeliveryOrigin::cowboy("superagent"),
            350,
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            "pre-restart-sa",
            Some("cowboy-superagent:op-7"),
            vec![serde_json::json!({"type": "text", "text": "sa body"})],
            "cold start failed".to_owned(),
        );
        assert!(
            hub.queue_and_drafts("s", |_| true).unwrap().0.is_empty(),
            "returned superagent prompt must never enter durable user queue"
        );

        hub.record_prompt_dispatch(
            "s",
            "managed-call:mc-3".to_owned(),
            crate::prompt_origin::DeliveryOrigin::cowboy("managed_call"),
            crate::prompt_origin::DeliveryOrigin::cowboy("managed_call"),
            360,
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            "pre-restart-mc",
            Some("managed-call:mc-3"),
            vec![serde_json::json!({"type": "text", "text": "mc body"})],
            "cold start failed".to_owned(),
        );
        let (queue, _) = hub.queue_and_drafts("s", |_| true).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some("managed-call:mc-3"));
        assert_eq!(
            queue[0].origin,
            Some(crate::prompt_origin::DeliveryOrigin::cowboy("managed_call"))
        );
    }

    #[tokio::test]
    async fn rejected_cmidless_prompt_retires_in_flight_tracking_after_turn_started() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_paused("s", true);
        hub.set_status("s", Status::Running, None);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());

        let rejected_cmd_id = runtime
            .try_prompt_traced_with_command_id(
                "s",
                vec![serde_json::json!({"type": "text", "text": "cmidless rejected"})],
                None,
                None,
                None,
            )
            .unwrap();
        let rejected_cmd = runtime.shared.pending.lock().remove(&rejected_cmd_id);
        prompt_tracking::observe_worker_event(
            &runtime.shared,
            "s",
            &RuntimeEvent::TurnStarted {
                turn_id: "turn-rejected".to_owned(),
                command_id: rejected_cmd_id.clone(),
            },
        );
        notice_recovery::handle_rejected_ack(
            &runtime.shared,
            "s",
            &rejected_cmd_id,
            rejected_cmd,
            false,
            Some("forward failed".to_owned()),
        );
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s",
            &rejected_cmd_id,
            None,
            vec![serde_json::json!({"type": "text", "text": "duplicate forged"})],
            "busy".to_owned(),
        );
        let (queue, _) = hub.queue_and_drafts("s", |_| true).expect("queue");
        assert_eq!(
            queue.len(),
            1,
            "rejected cmid-less prompt must be retired so later UndeliveredPrompt cannot duplicate it"
        );
        assert_eq!(queue[0].text, "cmidless rejected");
    }

    #[tokio::test]
    async fn reset_retires_attempted_unbound_prompt_before_idle_replacement() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_agent_session_id("s", "agent-1".into());
        hub.set_status("s", Status::Running, None);
        hub.adopt_worker_pending_prompt("s");
        let mut old = snapshot("s");
        old.state = WorkerState::Running;
        old.current_turn_id = None;
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![old.clone()]);
        runtime.connect_for_test();
        runtime.shared.pending.lock().insert(
            "lost".into(),
            CoreCommand::Prompt {
                session_id: "s".into(),
                command_id: "lost".into(),
                turn_id: "lost-turn".into(),
                content: vec![serde_json::json!({"type":"text","text":"uncertain"})],
                cmid: Some("lost-cmid".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        runtime.shared.attempted_sends.lock().insert("lost".into());
        runtime.shared.sent.lock().insert("lost".into());
        assert!(idle_snapshot_guard(&runtime.shared, &old).is_none());
        let supervisor = crate::supervisor::Supervisor::new_remote(
            hub.clone(),
            PathBuf::from("/tmp"),
            0,
            runtime.clone(),
        );
        supervisor.reload_session("s", false).unwrap();
        assert_eq!(hub.status("s"), Some(Status::Starting));
        let reset_id = runtime.shared.active_reset_commands.lock()["s"].clone();
        let mut replacement = old;
        replacement.worker_epoch = "epoch-2".into();
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(replacement),
            },
            &mut tokio::io::sink(),
        )
        .await
        .unwrap();
        assert!(hub.session_has_in_flight_prompt("s"));
        handle_frame(
            &runtime.shared,
            Frame::CommandAck {
                session_id: "s".into(),
                command_id: reset_id,
                accepted: true,
                reason: None,
                busy: None,
            },
            &mut tokio::io::sink(),
        )
        .await
        .unwrap();
        assert_eq!(hub.status("s"), Some(Status::Running));
        assert!(!hub.session_has_in_flight_prompt("s"));
        assert!(!runtime.shared.pending.lock().contains_key("lost"));
        let info = hub.session_info("s").unwrap();
        assert_eq!(info.queue_count, 0);
        assert_eq!(info.drafts_count, 1);
    }

    #[tokio::test]
    async fn reset_uses_existing_wire_and_preserves_replacement_declaration() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("s")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub,
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/worker".to_owned()),
        );
        let mut replacement = snapshot("s").launch.expect("launch metadata");
        replacement.agent_session_id = None;

        runtime.reset(replacement);
        runtime.shared.hub.set_status("s", Status::Starting, None);
        assert!(runtime.shared.resetting.lock().contains("s"));

        handle_frame(
            &runtime.shared,
            Frame::WorkerEvent {
                agent_no: None,
                session_id: "s".to_owned(),
                worker_epoch: "old-worker".to_owned(),
                diagnostics: Vec::new(),
                runtime_seq: 1,
                event: RuntimeEvent::Status {
                    state: WorkerState::Busy,
                    detail: None,
                },
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("late old-worker event");
        let mut late_snapshot = snapshot("s");
        late_snapshot.state = WorkerState::Busy;
        handle_frame(
            &runtime.shared,
            Frame::Snapshot {
                worker: Box::new(late_snapshot),
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("late old-worker snapshot");
        assert_eq!(runtime.shared.hub.status("s"), Some(Status::Starting));

        let reset_command_id = {
            let pending = runtime.shared.pending.lock();
            assert!(pending
                .values()
                .any(|command| matches!(command, CoreCommand::EnsureSession { session } if session.agent_session_id.is_none() && session.adopt_only)));
            pending
                .values()
                .find_map(|command| match command {
                    CoreCommand::StopSession { command_id, .. }
                        if command_id.starts_with("reset-") =>
                    {
                        Some(command_id.clone())
                    }
                    _ => None,
                })
                .expect("reset command")
        };
        assert!(
            runtime
                .shared
                .declarations
                .lock()
                .get("s")
                .is_some_and(|session| session.agent_session_id.is_none())
        );
        handle_frame(
            &runtime.shared,
            Frame::CommandAck {
                busy: None,
                session_id: "s".to_owned(),
                command_id: reset_command_id,
                accepted: true,
                reason: None,
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("reset acknowledgement");
        assert!(!runtime.shared.resetting.lock().contains("s"));
        assert_eq!(runtime.shared.hub.status("s"), Some(Status::Starting));
    }

    #[tokio::test]
    async fn a_launch_refused_for_a_missing_generation_is_noted_for_repin() {
        let hub = Hub::new();
        for id in ["missing", "other"] {
            hub.create_local_session(
                id.to_owned(),
                "claude-code".to_owned(),
                "/tmp".to_owned(),
                "test".to_owned(),
                crate::model::SessionOrigin::Web,
                false,
            );
        }
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: Vec::new(),
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub,
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/worker".to_owned()),
        );
        let refuse = |session: &str, reason: String| Frame::CommandAck {
            busy: None,
            session_id: session.to_owned(),
            command_id: format!("ensure:{session}"),
            accepted: false,
            reason: Some(reason),
        };
        // The exact detail a pre-marker Machine sent for the retired generation.
        handle_frame(
            &runtime.shared,
            refuse(
                "missing",
                format!(
                    "reading legacy Provider generation /state/plugins/claude-code/generations/{}/content/package.cowboy-provider",
                    "f".repeat(64)
                ),
            ),
            &mut tokio::io::sink(),
        )
        .await
        .expect("rejection");
        handle_frame(
            &runtime.shared,
            refuse("other", "worker exited before readiness".to_owned()),
            &mut tokio::io::sink(),
        )
        .await
        .expect("rejection");
        assert_eq!(
            runtime.shared.hub.provider_generation_missing_sessions(),
            vec!["missing".to_owned()]
        );
    }

    #[tokio::test]
    async fn replacement_snapshot_before_reset_acknowledgement_owns_the_session() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("s")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub,
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/worker".to_owned()),
        );
        let replaced = snapshot("s").worker_epoch;
        runtime.reset(snapshot("s").launch.expect("launch metadata"));
        let snapshot_frame = |epoch: &str, state| {
            let mut worker = snapshot("s");
            epoch.clone_into(&mut worker.worker_epoch);
            worker.state = state;
            Frame::Snapshot {
                worker: Box::new(worker),
            }
        };
        // The old worker's late report and the broker placeholder are not the
        // replacement; the replacement's report precedes the acknowledgement.
        for frame in [
            snapshot_frame(&replaced, WorkerState::Running),
            snapshot_frame("broker-s", WorkerState::Starting),
            snapshot_frame("replacement", WorkerState::Starting),
        ] {
            handle_frame(&runtime.shared, frame, &mut tokio::io::sink())
                .await
                .expect("snapshot during reset");
        }
        let reset_command_id = runtime
            .shared
            .pending
            .lock()
            .values()
            .find_map(|command| match command {
                CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-") => {
                    Some(command_id.clone())
                }
                _ => None,
            })
            .expect("reset command");
        handle_frame(
            &runtime.shared,
            Frame::CommandAck {
                busy: None,
                session_id: "s".to_owned(),
                command_id: reset_command_id,
                accepted: true,
                reason: None,
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("reset acknowledgement");
        assert_eq!(
            runtime
                .shared
                .workers
                .lock()
                .get("s")
                .map(|worker| worker.worker_epoch.clone()),
            Some("replacement".to_owned())
        );
        assert!(runtime.shared.reset_replacements.lock().is_empty());
    }

    #[tokio::test]
    async fn committed_target_binding_still_requires_old_worker_replacement() {
        let previous = crate::execution_environment::fixture().decode().unwrap();
        let mut replacement = previous.clone();
        replacement.revision += 1;
        replacement.environment.id = "55555555555555555555555555555555".into();
        replacement.environment.incarnation = "44444444444444444444444444444444".into();
        let record = |binding: &crate::execution_environment::BindingV1| {
            crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(binding).unwrap(),
            )
        };
        let mut old = snapshot("s");
        old.launch.as_mut().unwrap().execution_binding = Some(record(&previous));
        old.state = WorkerState::Running;
        old.current_turn_id = None;
        let runtime = RemoteRuntime::for_test(Hub::new(), vec![old.clone()]);
        assert_eq!(
            runtime.worker_execution_binding("s"),
            Some(previous.clone())
        );
        assert!(!runtime.worker_matches_execution("s", &replacement));
        let intent = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: format!("execution-wake-{}-{}", previous.id, previous.revision),
            previous,
        };
        assert!(intent.accepts(&replacement));
        let mut launch = old.launch.unwrap();
        launch.execution_binding = Some(record(&replacement));
        runtime
            .recover_execution(launch.clone(), intent.clone())
            .unwrap();
        runtime.ensure(launch);
        let pending = runtime.pending_for_test();
        assert!(pending.iter().any(|command| matches!(command,
            CoreCommand::RecoverExecutionSession { session, intent: saved, .. }
                if saved.as_ref() == &intent && session.agent_session_id.as_deref() == Some("agent-1")
                && session.execution_binding.as_ref().unwrap().decode().unwrap() == replacement)));
        assert!(
            !pending
                .iter()
                .any(|command| matches!(command, CoreCommand::EnsureSession { .. }))
        );
    }

    #[tokio::test]
    async fn execution_recovery_parks_unacknowledged_prompts_without_automatic_replay() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().unwrap();
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("s")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime =
            RemoteRuntime::new(hub, &bootstrap, "gen-1".into(), Some("/bin/worker".into()));
        runtime.prompt(
            "s",
            vec![serde_json::json!({"type":"text","text":"inspect before repeating"})],
            Some("original-prompt".into()),
        );
        let session = snapshot("s").launch.unwrap();
        runtime
            .recover_execution(
                session,
                crate::execution_environment::RecoveryV1 {
                    schema: 1,
                    phase: "recovering".into(),
                    operation_id: "repair-1".into(),
                    previous: crate::execution_environment::fixture().decode().unwrap(),
                },
            )
            .unwrap();
        let info = runtime.shared.hub.session_info("s").unwrap();
        assert_eq!(info.queue_count, 0);
        assert_eq!(info.drafts_count, 1);
        assert!(
            !runtime
                .shared
                .pending
                .lock()
                .values()
                .any(|command| matches!(command, CoreCommand::Prompt { .. }))
        );
        assert_eq!(
            runtime
                .shared
                .pending
                .lock()
                .values()
                .filter(|command| matches!(command, CoreCommand::RecoverExecutionSession { .. }))
                .count(),
            1
        );
        // A newly submitted prompt ensures its session immediately after
        // recovery is queued. Only the recovery command may launch this worker.
        runtime.ensure(snapshot("s").launch.unwrap());
        assert!(runtime.shared.resetting.lock().contains("s"));
        assert!(runtime.shared.config_startups.lock().contains("s"));
        assert!(
            !runtime
                .shared
                .pending
                .lock()
                .values()
                .any(|command| matches!(command, CoreCommand::EnsureSession { .. }))
        );
        runtime.shared.hub.set_status("s", Status::Running, None);
        assert_eq!(
            runtime.shared.hub.session_info("s").unwrap().drafts_count,
            1
        );
        // A failed replacement already has the new binding. Its recovery retry
        // must preserve uncertain delivery too, even though it uses normal reset.
        runtime.shared.pending.lock().clear();
        runtime.prompt(
            "s",
            vec![serde_json::json!({"type":"text","text":"uncertain replacement effect"})],
            Some("retry-prompt".into()),
        );
        runtime
            .retry_execution_recovery(snapshot("s").launch.unwrap())
            .unwrap();
        let info = runtime.shared.hub.session_info("s").unwrap();
        assert_eq!(info.queue_count, 0);
        assert_eq!(info.drafts_count, 2);
        assert!(
            !runtime
                .shared
                .pending
                .lock()
                .values()
                .any(|command| matches!(command, CoreCommand::Prompt { .. }))
        );
    }

    #[tokio::test]
    async fn idle_snapshot_keeps_the_guard_for_the_prompt_it_just_dispatched() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Starting, None);
        hub.submit(
            "s",
            "first".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.submit(
            "s",
            "second".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(
            rx.try_recv().is_err(),
            "Starting session must retain its queue"
        );

        let runtime = RemoteRuntime::for_test(hub, vec![]);
        let mut idle = snapshot("s");
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;

        assert!(apply_snapshot(&runtime.shared, &idle));
        assert_eq!(rx.recv().await.expect("first dispatch").text, "first");
        assert!(
            rx.try_recv().is_err(),
            "one idle snapshot must not dispatch two queued prompts"
        );
        let Some(crate::core::Outbound::SyncPatch { value, .. }) =
            runtime.shared.hub.queue_resync("s")
        else {
            panic!("queue snapshot");
        };
        assert_eq!(value["queue"][0]["text"], "second");
    }

    #[tokio::test]
    async fn idle_snapshot_cannot_release_channel_or_preflight_owned_dispatch() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);
        hub.submit(
            "s",
            "first".into(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.submit(
            "s",
            "second".into(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);
        let mut idle = snapshot("s");
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;
        assert!(idle_snapshot_guard(&runtime.shared, &idle).is_none());
        let first = rx.recv().await.unwrap();
        let preflight = first.clone();
        drop(first);
        // The async target check still owns the same prompt, even if a
        // duplicate idle/turn-completion edge arrives during its await.
        assert!(idle_snapshot_guard(&runtime.shared, &idle).is_none());
        hub.complete_turn("s");
        assert!(rx.try_recv().is_err());
        assert_eq!(hub.session_info("s").unwrap().queue_count, 1);
        drop(preflight); // Model synchronous handoff to the runtime.
        let stale_epoch = idle_snapshot_guard(&runtime.shared, &idle).unwrap();
        reconcile_idle_guard(&runtime.shared, "s", Some(stale_epoch));
        let second = rx.recv().await.unwrap();
        assert_eq!(second.text, "second");
        hub.reconcile_runtime_idle("s", stale_epoch);
        assert!(hub.session_has_in_flight_prompt("s"));
        assert!(idle_snapshot_guard(&runtime.shared, &idle).is_none());
    }

    #[tokio::test]
    async fn idle_snapshot_waits_for_controller_pending_prompt_before_reconciliation() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);
        hub.submit(
            "s",
            "first".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(rx.recv().await.expect("first dispatch").text, "first");
        hub.submit(
            "s",
            "second".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );

        let runtime = RemoteRuntime::for_test(hub, vec![snapshot("s")]);
        runtime.shared.pending.lock().insert(
            "prompt-in-transit".to_owned(),
            CoreCommand::Prompt {
                session_id: "s".to_owned(),
                command_id: "prompt-in-transit".to_owned(),
                trace: None,
                turn_id: "turn-in-transit".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "first"})],
                cmid: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        let mut idle = snapshot("s");
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;

        let guard_epoch = idle_snapshot_guard(&runtime.shared, &idle);
        reconcile_idle_guard(&runtime.shared, &idle.session_id, guard_epoch);
        assert!(
            rx.try_recv().is_err(),
            "pending prompt must retain the guard"
        );

        runtime.shared.pending.lock().clear();
        let guard_epoch = idle_snapshot_guard(&runtime.shared, &idle);
        reconcile_idle_guard(&runtime.shared, &idle.session_id, guard_epoch);
        assert_eq!(
            rx.recv().await.expect("dispatch after reconciliation").text,
            "second"
        );
    }

    #[tokio::test]
    async fn idle_snapshot_waits_for_broker_pending_prompt_before_reconciliation() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);
        hub.submit(
            "s",
            "first".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(rx.recv().await.expect("first dispatch").text, "first");
        hub.submit(
            "s",
            "second".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );

        let runtime = RemoteRuntime::for_test(hub, vec![snapshot("s")]);
        let mut snapshot_with_pending = snapshot("s");
        snapshot_with_pending.state = WorkerState::Running;
        snapshot_with_pending.current_turn_id = None;
        snapshot_with_pending.pending_prompt_count = 1;

        let guard_epoch = idle_snapshot_guard(&runtime.shared, &snapshot_with_pending);
        reconcile_idle_guard(
            &runtime.shared,
            &snapshot_with_pending.session_id,
            guard_epoch,
        );
        assert!(
            rx.try_recv().is_err(),
            "broker-owned prompt must retain the guard"
        );

        snapshot_with_pending.pending_prompt_count = 0;
        let guard_epoch = idle_snapshot_guard(&runtime.shared, &snapshot_with_pending);
        reconcile_idle_guard(
            &runtime.shared,
            &snapshot_with_pending.session_id,
            guard_epoch,
        );
        assert_eq!(
            rx.recv().await.expect("dispatch after broker drained").text,
            "second"
        );
    }

    #[tokio::test]
    async fn ready_event_reconciles_stale_in_flight_after_worker_restart() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);
        hub.submit(
            "s",
            "interrupted".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(rx.recv().await.expect("first dispatch").text, "interrupted");
        hub.submit(
            "s",
            "after restart".to_owned(),
            vec![],
            None,
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.set_status("s", Status::Starting, None);

        let mut starting = snapshot("s");
        starting.state = WorkerState::Starting;
        starting.current_turn_id = None;
        starting.last_runtime_seq = 0;
        let runtime = RemoteRuntime::for_test(hub, vec![starting]);

        handle_frame(
            &runtime.shared,
            Frame::WorkerEvent {
                agent_no: None,
                session_id: "s".to_owned(),
                worker_epoch: "epoch-1".to_owned(),
                diagnostics: Vec::new(),
                runtime_seq: 1,
                event: RuntimeEvent::Ready {
                    agent_session_id: Some("agent-1".to_owned()),
                },
            },
            &mut tokio::io::sink(),
        )
        .await
        .expect("replacement ready event");

        assert_eq!(
            rx.recv()
                .await
                .expect("queued dispatch after replacement became idle")
                .text,
            "after restart"
        );
    }

    #[tokio::test]
    async fn workspace_reset_keeps_native_thread_and_uses_replacement_cwd() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/old/checkout".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_agent_session_id("s", "codex-thread-1".to_owned());
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("s")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub.clone(),
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/worker".to_owned()),
        );
        let mut replacement = snapshot("s").launch.expect("launch metadata");
        replacement.cwd = "/new/checkout".to_owned();
        replacement.agent_session_id = Some("codex-thread-1".to_owned());

        runtime.reset(replacement);

        let pending = runtime.shared.pending.lock();
        assert!(pending.values().any(|command| {
            matches!(
                command,
                CoreCommand::EnsureSession { session }
                    if session.cwd == "/new/checkout"
                        && session.agent_session_id.as_deref() == Some("codex-thread-1")
            )
        }));
        assert!(pending.values().any(|command| {
            matches!(
                command,
                CoreCommand::StopSession { command_id, .. }
                    if command_id.starts_with("reset-")
            )
        }));
        assert_eq!(
            hub.session_info("s")
                .expect("session")
                .meta
                .agent_session_id
                .as_deref(),
            Some("codex-thread-1")
        );
    }

    #[tokio::test]
    async fn workspace_rejection_automatically_queues_worker_reset() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_agent_session_id("s", "agent-1".to_owned());
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot("s")]);

        reset_after_workspace_replacement(&runtime.shared, "s");

        let pending = runtime.pending_for_test();
        assert!(pending.iter().any(|command| matches!(
            command,
            CoreCommand::EnsureSession { session }
                if session.agent_session_id.as_deref() == Some("agent-1")
        )));
        assert!(pending.iter().any(|command| matches!(
            command,
            CoreCommand::StopSession { command_id, .. }
                if command_id.starts_with("reset-")
        )));
        assert_eq!(hub.status("s"), Some(Status::Starting));
    }

    #[tokio::test]
    async fn stale_idle_status_cannot_end_a_newer_remote_turn() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![snapshot("s")],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub,
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/worker".to_owned()),
        );
        let epoch = "worker-1".to_owned();

        for (runtime_seq, event) in [
            (
                1,
                RuntimeEvent::TurnStarted {
                    turn_id: "new-turn".to_owned(),
                    command_id: "new-prompt".to_owned(),
                },
            ),
            (
                2,
                RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
            ),
        ] {
            handle_frame(
                &runtime.shared,
                Frame::WorkerEvent {
                    agent_no: None,
                    session_id: "s".to_owned(),
                    worker_epoch: epoch.clone(),
                    runtime_seq,
                    event,
                    diagnostics: Vec::new(),
                },
                &mut tokio::io::sink(),
            )
            .await
            .expect("worker event");
        }
        assert_eq!(runtime.shared.hub.status("s"), Some(Status::Busy));
        assert_eq!(
            runtime
                .shared
                .workers
                .lock()
                .get("s")
                .and_then(|worker| worker.current_turn_id.as_deref()),
            Some("new-turn")
        );

        for (runtime_seq, event) in [
            (
                3,
                RuntimeEvent::TurnEnded {
                    usage: None,
                    turn_id: "new-turn".to_owned(),
                    stop_reason: "EndTurn".to_owned(),
                },
            ),
            (
                4,
                RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
            ),
        ] {
            handle_frame(
                &runtime.shared,
                Frame::WorkerEvent {
                    agent_no: None,
                    session_id: "s".to_owned(),
                    worker_epoch: epoch.clone(),
                    runtime_seq,
                    event,
                    diagnostics: Vec::new(),
                },
                &mut tokio::io::sink(),
            )
            .await
            .expect("worker event");
        }
        assert_eq!(runtime.shared.hub.status("s"), Some(Status::Running));
    }

    #[tokio::test]
    async fn a_stopping_controller_leaves_later_events_unacknowledged() {
        let hub = Hub::new();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let (client, mut broker) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = client.into_split();
        // Persistence is about to close: nothing consumed from here on could
        // be stored, so nothing may be acknowledged. No stop notification is
        // pending, so the buffered event is what the loop sees.
        runtime.shared.shutdown.store(true, Ordering::Release);
        write_frame(
            &mut broker,
            &Frame::WorkerEvent {
                agent_no: None,
                session_id: "s".into(),
                worker_epoch: "epoch-1".into(),
                runtime_seq: 1,
                event: RuntimeEvent::TurnStarted {
                    turn_id: "turn-1".into(),
                    command_id: "command-1".into(),
                },
                diagnostics: Vec::new(),
            },
        )
        .await
        .expect("event written");
        let (_notify_tx, mut notify_rx) = mpsc::unbounded_channel();
        let stopped = tokio::time::timeout(
            Duration::from_secs(2),
            Box::pin(connected(
                &runtime.shared,
                FrameReader::new(reader),
                writer,
                Vec::new(),
                &mut notify_rx,
            )),
        )
        .await;
        assert!(
            matches!(stopped, Ok(Ok(()))),
            "a stopping Controller kept consuming runtime events"
        );
        drop(stopped);
        while let Ok(Ok(Some(frame))) =
            tokio::time::timeout(Duration::from_millis(200), read_frame(&mut broker)).await
        {
            assert!(
                !matches!(frame, Frame::Ack { .. }),
                "a stopping Controller acknowledged an event it cannot persist"
            );
        }
    }

    #[tokio::test]
    async fn shutdown_returns_unacknowledged_prompt_to_queue() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: Vec::new(),
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub.clone(),
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/false".to_owned()),
        );
        runtime.prompt(
            "s",
            vec![serde_json::json!({"type": "text", "text": "keep me"})],
            Some("cmid-1".to_owned()),
        );
        runtime.graceful_shutdown(Duration::ZERO).await;
        assert_eq!(hub.session_info("s").expect("session").queue_count, 1);
    }

    #[tokio::test]
    async fn shutdown_does_not_duplicate_prompt_already_owned_by_broker() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: Vec::new(),
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub.clone(),
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/false".to_owned()),
        );
        let command_id = runtime.prompt(
            "s",
            vec![serde_json::json!({"type": "text", "text": "owned"})],
            Some("cmid-2".to_owned()),
        );
        runtime.shared.sent.lock().insert(command_id);
        runtime.shared.connected.store(true, Ordering::Release);
        runtime.graceful_shutdown(Duration::ZERO).await;
        assert_eq!(hub.session_info("s").expect("session").queue_count, 0);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn streamed_worker_exited_event_acknowledges_without_deadlocking() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (left, _right) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = left.into_split();
        let binding_v1 = crate::execution_environment::BindingV1 {
            schema: 1,
            id: "bind-exit".to_owned(),
            revision: 1,
            runtime: crate::execution_environment::RuntimeLocation {
                machine_id: "ovh".to_owned(),
                cwd: "/runtime".to_owned(),
            },
            environment: crate::execution_environment::EnvironmentLocation {
                machine_id: "hawk".to_owned(),
                id: "env-1".to_owned(),
                incarnation: "inc-1".to_owned(),
                executor_digest: format!("sha256:{}", "a".repeat(64)),
                protocol: 1,
            },
            workspace: crate::execution_environment::WorkspaceLocation {
                id: "proj".to_owned(),
                worktree_id: "wt".to_owned(),
                source_path: "/src".to_owned(),
                cwd: "/wt".to_owned(),
            },
            access: crate::execution_environment::ExecutionAccess::Project,
            managed: None,
        };
        let binding = crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(&binding_v1).expect("serialize binding"),
        );
        let worker = WorkerSnapshot {
            agent_no: None,
            session_id: "s".to_owned(),
            worker_epoch: "epoch-exit".to_owned(),
            generation: "gen-1".to_owned(),
            executable: Some("/bin/false".to_owned()),
            launch: Some(StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "s".to_owned(),
                provider: "antigravity".to_owned(),
                provider_version: "1.0.0".to_owned(),
                provider_generation_digest: "sha256:test".to_owned(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/tmp".to_owned(),
                agent_session_id: Some("ag-1".to_owned()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: "gen-1".to_owned(),
                fallback_for: None,
                adopt_only: false,
                execution_binding: Some(binding.clone()),
                extensions: None,
                mcp_plan: None,
                native_fork: None,
                subagent_policy: None,
                swarm_policy: None,
                workflow_agent_policy: None,
                delegation_launch: None,
                initial_config_preferences: None,
            }),
            state: WorkerState::Running,
            agent_session_id: Some("ag-1".to_owned()),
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
        };
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-machine-broker.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: vec![worker],
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(
            hub.clone(),
            &bootstrap,
            "gen-1".to_owned(),
            Some("/bin/false".to_owned()),
        );
        let mut written = Vec::new();
        tokio::time::timeout(
            Duration::from_secs(2),
            handle_frame(
                &runtime.shared,
                Frame::WorkerEvent {
                    agent_no: None,
                    session_id: "s".to_owned(),
                    worker_epoch: "epoch-exit".to_owned(),
                    runtime_seq: 1,
                    event: RuntimeEvent::Status {
                        state: WorkerState::Exited,
                        detail: None,
                    },
                    diagnostics: Vec::new(),
                },
                &mut written,
            ),
        )
        .await
        .expect("streamed WorkerState::Exited must not deadlock shared.workers")
        .expect("handle_frame succeeded");
        let mut ack_reader = FrameReader::new(written.as_slice());
        let ack = ack_reader
            .next()
            .await
            .expect("read ack")
            .expect("ack frame");
        assert!(
            matches!(
                ack,
                Frame::Ack {
                    ref session_id,
                    ref worker_epoch,
                    runtime_seq: 1,
                } if session_id == "s" && worker_epoch == "epoch-exit"
            ),
            "expected Frame::Ack for streamed WorkerState::Exited, got {ack:?}"
        );

        let cleanup_request = crate::execution_protocol::RuntimeRequest {
            session_id: "s".to_owned(),
            worker_epoch: "epoch-exit".to_owned(),
            request_id: "req-1".to_owned(),
            binding: binding_v1,
            command: crate::execution_protocol::Command::Invoke {
                invocation: crate::execution_protocol::Invocation {
                    operation_id: "op-1".to_owned(),
                    method: "process/terminate".to_owned(),
                    params: serde_json::json!({"processId": "p1"}),
                },
                wait_ms: 1000,
            },
        };
        assert!(
            runtime.execution_owner_matches(&cleanup_request),
            "streamed Exited event must preserve departing cleanup authorization"
        );
    }

    #[tokio::test]
    async fn r3_superseded_ensure_write_does_not_mark_newer_version_sent() {
        struct SupersedeOnWrite {
            shared: Arc<Shared>,
            replacement: Option<StartSession>,
            buf: Vec<u8>,
        }
        impl tokio::io::AsyncWrite for SupersedeOnWrite {
            fn poll_write(
                mut self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                data: &[u8],
            ) -> std::task::Poll<std::io::Result<usize>> {
                if let Some(replacement) = self.replacement.take() {
                    let mut pending = self.shared.pending.lock();
                    pending.insert(
                        "ensure:r3-m11".into(),
                        CoreCommand::EnsureSession {
                            session: replacement,
                        },
                    );
                }
                self.buf.extend_from_slice(data);
                std::task::Poll::Ready(Ok(data.len()))
            }
            fn poll_flush(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Ok(()))
            }
            fn poll_shutdown(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Ok(()))
            }
        }

        let hub = Hub::new();
        hub.create_local_session(
            "r3-m11".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let worker = snapshot("r3-m11");
        let runtime = RemoteRuntime::for_test(hub, vec![worker.clone()]);
        runtime.connect_for_test();
        let mut v1 = worker.launch.clone().unwrap();
        v1.provider_version = "1.0.0".into();
        let mut v2 = v1.clone();
        v2.provider_version = "2.0.0".into();
        runtime.reset(v1);
        let v1_ver = runtime
            .shared
            .pending
            .lock()
            .version("ensure:r3-m11")
            .unwrap();

        let mut writer = SupersedeOnWrite {
            shared: Arc::clone(&runtime.shared),
            replacement: Some(v2),
            buf: Vec::new(),
        };
        send_pending(&runtime.shared, &mut writer).await.unwrap();

        let v2_ver = runtime
            .shared
            .pending
            .lock()
            .version("ensure:r3-m11")
            .unwrap();
        assert_ne!(v1_ver, v2_ver);
        assert!(
            !runtime.shared.sent.lock().contains("ensure:r3-m11"),
            "R3-M11: late completion of v1 write must NOT mark newer v2 EnsureSession as sent"
        );
        assert_eq!(
            runtime.shared.sent_ensure_versions.lock().get("r3-m11"),
            None,
            "R3-M11: stale v1 version must NOT be recorded in sent_ensure_versions"
        );
    }

    fn r5_running_worker(
        session_id: &str,
        epoch: &str,
        pending_prompt_count: u64,
    ) -> WorkerSnapshot {
        WorkerSnapshot {
            agent_no: None,
            session_id: session_id.into(),
            worker_epoch: epoch.into(),
            generation: "gen-1".into(),
            executable: Some("/bin/false".into()),
            launch: None,
            state: WorkerState::Running,
            agent_session_id: Some(format!("native-{session_id}")),
            native_thread_materialized: Some(true),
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
            pending_prompt_count,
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
        }
    }

    fn r5_runtime_with_workers(hub: Hub, workers: Vec<WorkerSnapshot>) -> Arc<RemoteRuntime> {
        let (client, _server) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = client.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-r5.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers,
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        RemoteRuntime::new(hub, &bootstrap, "gen-1".into(), None)
    }

    async fn r5_next_in_flight_write(
        store_rx: &mut crate::core::StoreReceiver,
    ) -> (
        u64,
        Vec<crate::core::QueuedMessage>,
        crate::store::InFlightPromptOp,
    ) {
        loop {
            if let crate::core::StoreWrite::UpdatePendingInFlight {
                ack_id: Some(id),
                queue,
                op,
                ..
            } = tokio::time::timeout(Duration::from_secs(2), store_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                return (id, queue, op);
            }
        }
    }

    #[tokio::test]
    async fn r5_h1_undelivered_prompt_defers_ack_until_atomic_salvage_commits() {
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, mut store_rx) = crate::core::StoreSink::channel(32, health);
        let hub = Hub::with_store(Some(sink));
        let acks = hub.store_ack_sink();
        hub.create_local_session(
            "s-h1".into(),
            "antigravity".into(),
            "/tmp".into(),
            "s-h1".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        hub.set_status("s-h1", Status::Running, None);
        let runtime =
            r5_runtime_with_workers(hub.clone(), vec![r5_running_worker("s-h1", "epoch-h1", 1)]);

        // Admit a cmid-less prompt and commit its Upsert write.
        let cmd_id = runtime
            .try_prompt_traced_with_command_id(
                "s-h1",
                vec![serde_json::json!({"type": "text", "text": "trusted payload"})],
                None,
                None,
                Some("cmd-h1".into()),
            )
            .expect("admit prompt");
        let (upsert_ack, _, _) = r5_next_in_flight_write(&mut store_rx).await;
        acks.complete(upsert_ack, Ok(true));
        tokio::task::yield_now().await;

        // Deliver UndeliveredPrompt while holding its atomic Salvage transaction unacked.
        let (mut wire_w, mut wire_r) = tokio::io::duplex(4096);
        let shared = Arc::clone(&runtime.shared);
        let handle_task = tokio::spawn(async move {
            handle_frame(
                &shared,
                Frame::WorkerEvent {
                    agent_no: None,
                    session_id: "s-h1".into(),
                    worker_epoch: "epoch-h1".into(),
                    runtime_seq: 1,
                    event: RuntimeEvent::UndeliveredPrompt {
                        command_id: cmd_id,
                        cmid: None,
                        content: vec![serde_json::json!({"type": "text", "text": "forged"})],
                        error: "worker recycling".into(),
                    },
                    diagnostics: Vec::new(),
                },
                &mut wire_w,
            )
            .await
        });

        let (salvage_ack, salvage_queue, salvage_op) = r5_next_in_flight_write(&mut store_rx).await;
        assert!(matches!(
            salvage_op,
            crate::store::InFlightPromptOp::Salvage {
                ref command_id,
                ref receipt_key,
                require_tracked: true,
            } if command_id == "cmd-h1" && receipt_key == "worker:epoch-h1:1"
        ));
        assert_eq!(salvage_queue.len(), 1);
        assert_eq!(salvage_queue[0].text, "trusted payload");

        // Before SQL commits, NO Frame::Ack may be sent and Hub queue is still empty.
        let mut frame_reader = FrameReader::new(&mut wire_r);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), frame_reader.next())
                .await
                .is_err(),
            "R5-H1: Frame::Ack must NOT advance before atomic Salvage commits"
        );
        assert!(hub.queue_and_drafts("s-h1", |_| true).unwrap().0.is_empty());

        // Complete the atomic SQL transaction -> Frame::Ack is sent and Hub queue has the prompt.
        acks.complete(salvage_ack, Ok(true));
        handle_task.await.unwrap().expect("handle_frame ok");
        let ack = frame_reader.next().await.unwrap().expect("Frame::Ack");
        assert!(matches!(
            ack,
            Frame::Ack {
                ref session_id,
                ref worker_epoch,
                runtime_seq: 1,
            } if session_id == "s-h1" && worker_epoch == "epoch-h1"
        ));
        let (queued, _) = hub.queue_and_drafts("s-h1", |_| true).unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].text, "trusted payload");
    }

    #[tokio::test]
    async fn r5_h2_prompt_handoff_blocks_send_pending_until_durable_commit_and_transfers_queue() {
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, mut store_rx) = crate::core::StoreSink::channel(32, health);
        let hub = Hub::with_store(Some(sink));
        hub.pin_test_runtime("antigravity=local");
        let acks = hub.store_ack_sink();
        let (disp_tx, mut disp_rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(disp_tx);
        hub.create_local_session(
            "s-h2".into(),
            "antigravity".into(),
            "/tmp".into(),
            "s-h2".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        // Queue prompt while paused, then unpause so drain_head pops it.
        hub.set_status("s-h2", Status::Running, None);
        hub.set_paused("s-h2", true);
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.submit(
            "s-h2",
            "queued prompt".into(),
            vec![serde_json::json!({"type": "text", "text": "queued prompt"})],
            None,
            &caller,
        );
        hub.set_paused("s-h2", false);
        let req = disp_rx.try_recv().expect("drained dispatch request");
        assert!(hub.queue_and_drafts("s-h2", |_| true).unwrap().0.is_empty());

        // Verify the drain_head UpdatePending STILL preserved the row in durable queue!
        let mut saw_preserved = false;
        while let Ok(write) = store_rx.try_recv() {
            if let crate::core::StoreWrite::UpdatePending { queue, .. } = write {
                assert_eq!(
                    queue.len(),
                    1,
                    "R5-H2: durable queue must retain popped prompt until atomic handoff commits"
                );
                assert_eq!(queue[0].text, "queued prompt");
                saw_preserved = true;
            }
        }
        assert!(saw_preserved);

        let runtime = r5_runtime_with_workers(hub.clone(), Vec::new());
        runtime
            .try_prompt_traced_with_command_id(
                "s-h2",
                req.content,
                None,
                None,
                Some("cmd-h2".into()),
            )
            .expect("admitted prompt");

        // Atomic handoff write removes row from queue AND inserts cmd-h2 in one TX.
        let (upsert_ack, handoff_queue, handoff_op) = loop {
            if let crate::core::StoreWrite::UpdatePendingInFlight {
                ack_id: Some(id),
                queue,
                op,
                ..
            } = store_rx.recv().await.expect("atomic handoff write")
            {
                break (id, queue, op);
            }
        };
        assert!(handoff_queue.is_empty());
        assert!(matches!(
            handoff_op,
            crate::store::InFlightPromptOp::Upsert {
                ref command_id,
                update_pending_queue: true,
                ..
            } if command_id == "cmd-h2"
        ));

        // Before SQL commits, send_pending MUST NOT transmit CoreCommand::Prompt!
        let mut wire = Vec::new();
        send_pending(&runtime.shared, &mut wire).await.unwrap();
        assert!(
            wire.is_empty(),
            "R5-H2: CoreCommand::Prompt must not be sent before durable tracking commits"
        );

        // Once SQL commits, send_pending transmits CoreCommand::Prompt immediately.
        acks.complete(upsert_ack, Ok(true));
        tokio::task::yield_now().await;
        send_pending(&runtime.shared, &mut wire).await.unwrap();
        let mut wire_reader = FrameReader::new(wire.as_slice());
        let sent = wire_reader
            .next()
            .await
            .unwrap()
            .expect("sent prompt frame");
        assert!(matches!(
            sent,
            Frame::CoreCommand {
                command: CoreCommand::Prompt { ref command_id, .. },
            } if command_id == "cmd-h2"
        ));
    }

    #[tokio::test]
    async fn r5_h5_reconnect_snapshot_with_pending_prompt_adopts_guard_before_projecting_running() {
        let hub = Hub::new();
        hub.pin_test_runtime("antigravity=local");
        let (disp_tx, mut disp_rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(disp_tx);
        hub.create_local_session(
            "s-h5".into(),
            "antigravity".into(),
            "/tmp".into(),
            "s-h5".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        // Simulate post-restart restored session waiting to project Running with a queued follow-up.
        hub.set_status("s-h5", Status::Starting, None);
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.submit(
            "s-h5",
            "follow-up q2".into(),
            vec![serde_json::json!({"type": "text", "text": "follow-up q2"})],
            None,
            &caller,
        );
        assert!(disp_rx.try_recv().is_err());

        let (client, _server) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = client.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-h5.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: Vec::new(),
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(hub.clone(), &bootstrap, "gen-1".into(), None);

        // Reconnect snapshot: Running with pending_prompt_count == 1 (accepted prompt waiting on config fence).
        let mut snap = WorkerSnapshot {
            agent_no: None,
            session_id: "s-h5".into(),
            worker_epoch: "epoch-h5".into(),
            generation: "gen-1".into(),
            executable: Some("/bin/false".into()),
            launch: None,
            state: WorkerState::Running,
            agent_session_id: Some("native-h5".into()),
            native_thread_materialized: Some(true),
            current_turn_id: None,
            supports_current_turn: false,
            delivery_controls: crate::runtime_wire::DeliveryControls::default(),
            btw: None,
            wrap_up_steering: false,
            supports_subagent_cancel: false,
            last_runtime_seq: 5,
            pending_permissions: Vec::new(),
            config_options: None,
            context_used: None,
            context_size: None,
            pending_prompt_count: 1,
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
        };
        assert!(snapshot::apply_snapshot(&runtime.shared, &snap));
        assert!(
            disp_rx.try_recv().is_err(),
            "R5-H5: reconnect snapshot with pending_prompt_count > 0 must adopt guard before projecting Running"
        );
        assert!(hub.current_in_flight_epoch("s-h5").is_some());

        // Once the accepted prompt clears (pending_prompt_count == 0), idle reconciliation drains follow-up q2.
        snap.pending_prompt_count = 0;
        snap.last_runtime_seq = 6;
        assert!(snapshot::apply_snapshot(&runtime.shared, &snap));
        let drained = disp_rx.try_recv().expect("follow-up drained once idle");
        assert_eq!(drained.text, "follow-up q2");
    }

    #[test]
    fn r5_m6_stale_turn_ended_preserves_active_turn_permissions_compaction_and_completion() {
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, mut store_rx) = crate::core::StoreSink::channel(64, health);
        let hub = Hub::with_store(Some(sink));
        hub.create_local_session(
            "s-m6".into(),
            "antigravity".into(),
            "/tmp".into(),
            "s-m6".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        hub.set_status("s-m6", Status::Busy, None);
        hub.note_turn_started("s-m6", "turn-2");
        hub.set_active_turn_compacting("s-m6", true);
        hub.push(
            "s-m6",
            Event::PermissionRequest {
                request_id: "perm-turn-2".into(),
                tool_call: serde_json::json!({"title": "run"}),
                options: serde_json::json!([]),
            },
        );
        hub.push(
            "s-m6",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": "msg-turn-2",
                    "content": {"type": "text", "text": "in-progress reply"},
                }),
            },
        );
        while store_rx.try_recv().is_ok() {}

        // Stale TurnEnded from superseded turn-1 arrives while turn-2 is active.
        project_turn_ended(&hub, "s-m6", "turn-1", "end_turn", None);

        let info = hub.session_info("s-m6").expect("session");
        assert!(
            !info.meta.attention.is_empty(),
            "R5-M6: stale TurnEnded must NOT clear active turn root permission attention"
        );
        assert!(
            hub.is_active_turn_compacting("s-m6"),
            "R5-M6: stale TurnEnded must NOT clear active turn compaction state"
        );
        assert!(hub.is_current_or_untracked_turn("s-m6", "turn-2"));

        let mut saw_historical_record = false;
        while let Ok(write) = store_rx.try_recv() {
            assert!(
                !matches!(write, crate::core::StoreWrite::RecordTurnCompletion(_)),
                "R5-M6: stale TurnEnded must NOT record active turn's reply as completed"
            );
            if let crate::core::StoreWrite::AppendEvent(env) = write {
                assert!(
                    !matches!(env.event, Event::TurnEnd { .. }),
                    "R5-M6: stale TurnEnded must NOT append unscoped Event::TurnEnd"
                );
                if let Event::Update { update } = env.event
                    && update["sessionUpdate"] == "historical_turn_end"
                    && update["turnId"] == "turn-1"
                {
                    saw_historical_record = true;
                }
            }
        }
        assert!(
            saw_historical_record,
            "R5-M6: historical completion data must be preserved via turn-bound projection"
        );
    }

    #[tokio::test]
    async fn r5_m7_salvage_receipt_only_releases_matching_dispatch_epoch_never_newer_prompt() {
        let hub = Hub::new();
        let (disp_tx, mut disp_rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(disp_tx);
        hub.create_local_session(
            "s-m7".into(),
            "antigravity".into(),
            "/tmp".into(),
            "s-m7".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        hub.set_status("s-m7", Status::Running, None);
        let caller = crate::prompt_origin::RequestCaller::Person;

        // Dispatch prompt P1 -> claims epoch E1.
        hub.submit(
            "s-m7",
            "prompt 1".into(),
            vec![serde_json::json!({"type": "text", "text": "prompt 1"})],
            Some("cmid-1".into()),
            &caller,
        );
        let req1 = disp_rx.try_recv().expect("P1 dispatched");
        let epoch1 = req1.ownership.epoch();
        let (client, _server) = UnixStream::pair().expect("socket pair");
        let (reader, writer) = client.into_split();
        let bootstrap = RemoteBootstrap {
            socket: PathBuf::from("/tmp/unused-m7.sock"),
            reader: FrameReader::new(reader),
            writer,
            workers: Vec::new(),
            buffered: Vec::new(),
            protocol: PROTOCOL_VERSION,
        };
        let runtime = RemoteRuntime::new(hub.clone(), &bootstrap, "gen-1".into(), None);
        runtime
            .try_prompt_traced_with_command_id(
                "s-m7",
                req1.content,
                req1.cmid,
                None,
                Some("cmd-p1".into()),
            )
            .expect("track P1 at E1");

        // Suppose a newer prompt P2 later claimed the session (epoch E2 > E1).
        hub.clear_in_flight("s-m7");
        hub.submit(
            "s-m7",
            "prompt 2".into(),
            vec![serde_json::json!({"type": "text", "text": "prompt 2"})],
            Some("cmid-2".into()),
            &caller,
        );
        let req2 = disp_rx.try_recv().expect("P2 dispatched");
        let epoch2 = req2.ownership.epoch();
        assert_ne!(epoch1, epoch2);

        // Late shutdown salvage for P1 arrives while P2 owns E2.
        prompt_tracking::handle_undelivered_prompt(
            &runtime.shared,
            "s-m7",
            "cmd-p1",
            Some("cmid-1"),
            vec![serde_json::json!({"type": "text", "text": "forged"})],
            "shutdown salvage".into(),
        );

        // P1 content is requeued, AND P2's in-flight guard E2 stays intact (no overlapping P1 dispatch)!
        assert_eq!(hub.current_in_flight_epoch("s-m7"), Some(epoch2));
        assert!(
            disp_rx.try_recv().is_err(),
            "R5-M7: salvage of P1 (E1) must NOT clear newer prompt P2's guard (E2)"
        );
        let (queued, _) = hub.queue_and_drafts("s-m7", |_| true).unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].text, "prompt 1");
    }
}
