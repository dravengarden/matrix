//! Off-loop Machine liveness, inventory persistence, and independent monotonic
//! revocation fencing.
//!
//! Keeps SQLite writes and revocation polls off the WebSocket read
//! loop so transient database contention (for example `SQLITE_BUSY` during a
//! reconnect replay burst) never freezes frame intake or drops a healthy
//! Machine connection.
//!
//! Revocation verification runs on its own task independent of inventory and
//! heartbeat writes, bounded by a monotonic wall-clock fencing deadline
//! (`MACHINE_HEARTBEAT_TIMEOUT`). When a check returns `Ok(false)` or the
//! deadline expires (even under a stalled DB query), the exact connection token
//! and runtime router entry are retired immediately before signalling the
//! WebSocket loop to close.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::{Notify, oneshot, watch};

use super::*;
use crate::machine_control::ConnectionToken;
use crate::provider_service::ObservedDelivery;
use crate::remote_runtime::RemoteRuntime;

/// Minimum spacing between plain `last_seen_at` database writes when no
/// inventory change is pending.
const LIVENESS_FLUSH_INTERVAL: Duration = Duration::from_secs(5);
/// Interval between off-loop revocation/epoch-currency checks.
const REVOCATION_CHECK_INTERVAL: Duration = Duration::from_secs(2);
/// Retry backoff after a transient DB error on liveness or inventory writes.
const LIVENESS_RETRY_DELAY: Duration = Duration::from_secs(2);
/// Monotonic wall-clock window tolerated without a confirmed current epoch
/// before failing closed and retiring the connection token.
const REVOCATION_FENCE_WINDOW: Duration = MACHINE_HEARTBEAT_TIMEOUT;

#[derive(Clone, Copy)]
struct LivenessTiming {
    flush_interval: Duration,
    revocation_interval: Duration,
    retry_delay: Duration,
    fence_window: Duration,
}

impl Default for LivenessTiming {
    fn default() -> Self {
        Self {
            flush_interval: LIVENESS_FLUSH_INTERVAL,
            revocation_interval: REVOCATION_CHECK_INTERVAL,
            retry_delay: LIVENESS_RETRY_DELAY,
            fence_window: REVOCATION_FENCE_WINDOW,
        }
    }
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type ContradictedDeliveries = Vec<(String, ObservedDelivery)>;

trait LivenessBackend: Send + Sync + 'static {
    fn machine_seen<'a>(
        &'a self,
        machine_id: &'a str,
        connection_epoch: &'a str,
        inventory: Option<&'a serde_json::Value>,
    ) -> BoxFuture<'a, anyhow::Result<bool>>;

    fn connection_is_current<'a>(
        &'a self,
        machine_id: &'a str,
        connection_epoch: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>>;

    /// Synchronously invalidate delivery receipts contradicted by a committed
    /// inventory snapshot before any cancellable post-commit await runs.
    fn apply_contradicted_deliveries(
        &self,
        machine_id: &str,
        contradicted_deliveries: &ContradictedDeliveries,
    );

    fn publish_machine_snapshots(&self) -> BoxFuture<'_, ()>;

    /// Immediately retire the exact in-memory connection token and runtime
    /// router entry so runtime frames and bulk lanes lose authority right away.
    fn fence_connection(&self);
}

struct LiveBackend {
    state: Arc<AppState>,
    store: Store,
    machine_id: String,
    connection: ConnectionToken,
    connected_runtime: Arc<RemoteRuntime>,
    writer_abort: tokio::task::AbortHandle,
}

impl LivenessBackend for LiveBackend {
    fn machine_seen<'a>(
        &'a self,
        machine_id: &'a str,
        connection_epoch: &'a str,
        inventory: Option<&'a serde_json::Value>,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(
            self.store
                .machine_seen(machine_id, connection_epoch, inventory),
        )
    }

    fn connection_is_current<'a>(
        &'a self,
        machine_id: &'a str,
        connection_epoch: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            self.store
                .control_reads()
                .machine_connection_is_current(machine_id, connection_epoch)
                .await
        })
    }

    fn apply_contradicted_deliveries(
        &self,
        machine_id: &str,
        contradicted_deliveries: &ContradictedDeliveries,
    ) {
        provider_auth_flow::reconciler::apply_contradicted_deliveries(
            &self.state,
            machine_id,
            contradicted_deliveries,
        );
    }

    fn publish_machine_snapshots(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.state.machine_snapshots.publish())
    }

    fn fence_connection(&self) {
        // Retire the MachineControl token and abort the socket writer FIRST so
        // buffered credentials cannot begin sending while runtime/browser
        // teardown runs.
        self.state
            .machine_control
            .remove_if_current(&self.connection);
        self.writer_abort.abort();
        self.state
            .runtime_router
            .remove_if_current(&self.machine_id, &self.connected_runtime);
        self.state.accounts.browsers.disconnected(&self.connection);
    }
}

struct PendingInventory {
    seq: u64,
    value: serde_json::Value,
}

struct PendingLiveness {
    heartbeat_pending: bool,
    queued_inventory_seq: u64,
    inventory: Option<PendingInventory>,
    contradictions: BTreeMap<String, ObservedDelivery>,
    last_flushed_at: Instant,
    flush_interval: Duration,
}

impl PendingLiveness {
    fn new(now: Instant, flush_interval: Duration) -> Self {
        Self {
            heartbeat_pending: false,
            queued_inventory_seq: 0,
            inventory: None,
            contradictions: BTreeMap::new(),
            last_flushed_at: now,
            flush_interval,
        }
    }
}

struct WatchdogState {
    last_confirmed_at: Instant,
    fenced: bool,
}

/// Serializes deadline checks, liveness confirmations (both writes and polls),
/// and one-shot connection fencing under one state lock so a late positive DB
/// result can never extend an expired fencing window.
struct LivenessGate {
    state: Mutex<WatchdogState>,
    fence_window: Duration,
    tx: Mutex<Option<oneshot::Sender<()>>>,
}

impl LivenessGate {
    fn new(now: Instant, fence_window: Duration, tx: oneshot::Sender<()>) -> Self {
        Self {
            state: Mutex::new(WatchdogState {
                last_confirmed_at: now,
                fenced: false,
            }),
            fence_window,
            tx: Mutex::new(Some(tx)),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let state = self.state.lock();
        (!state.fenced).then(|| state.last_confirmed_at + self.fence_window)
    }

    fn elapsed_since_confirmed(&self) -> Duration {
        self.state.lock().last_confirmed_at.elapsed()
    }

    fn fire_fence(&self, backend: &dyn LivenessBackend) {
        backend.fence_connection();
        if let Some(tx) = self.tx.lock().take() {
            let _ = tx.send(());
        }
    }

    fn fence_now(&self, backend: &dyn LivenessBackend) {
        let should_fire = {
            let mut state = self.state.lock();
            if state.fenced {
                false
            } else {
                state.fenced = true;
                true
            }
        };
        if should_fire {
            self.fire_fence(backend);
        }
    }

    fn fence_if_expired(&self, backend: &dyn LivenessBackend) -> bool {
        let (fenced, should_fire) = {
            let mut state = self.state.lock();
            let now = Instant::now();
            if state.fenced {
                (true, false)
            } else if now >= state.last_confirmed_at + self.fence_window {
                state.fenced = true;
                (true, true)
            } else {
                (false, false)
            }
        };
        if should_fire {
            self.fire_fence(backend);
        }
        fenced
    }

    fn confirm_or_fence(&self, backend: &dyn LivenessBackend) -> Option<Instant> {
        let (confirmed, should_fire) = {
            let mut state = self.state.lock();
            let now = Instant::now();
            if state.fenced {
                (None, false)
            } else if now >= state.last_confirmed_at + self.fence_window {
                state.fenced = true;
                (None, true)
            } else {
                state.last_confirmed_at = state.last_confirmed_at.max(now);
                (Some(now), false)
            }
        };
        if should_fire {
            self.fire_fence(backend);
        }
        confirmed
    }

    #[cfg(test)]
    fn confirm_or_fence_at(&self, now: Instant, backend: &dyn LivenessBackend) -> bool {
        let (confirmed, should_fire) = {
            let mut state = self.state.lock();
            if state.fenced {
                (false, false)
            } else if now >= state.last_confirmed_at + self.fence_window {
                state.fenced = true;
                (false, true)
            } else {
                state.last_confirmed_at = state.last_confirmed_at.max(now);
                (true, false)
            }
        };
        if should_fire {
            self.fire_fence(backend);
        }
        confirmed
    }
}

/// Abort handle owning both off-loop tasks (write flusher and independent
/// revocation watchdog) for one Machine connection.
pub struct LivenessTasks {
    write_task: tokio::task::JoinHandle<()>,
    revocation_task: tokio::task::JoinHandle<()>,
}

impl LivenessTasks {
    pub fn abort(self) {
        self.write_task.abort();
        self.revocation_task.abort();
    }
}

/// Non-blocking handle held by one Machine connection's read loop to enqueue
/// coalesced liveness and inventory persistence.
#[derive(Clone)]
pub struct MachineLivenessHandle {
    pending: Arc<Mutex<PendingLiveness>>,
    notify: Arc<Notify>,
    committed_inventory_rx: watch::Receiver<u64>,
}

impl MachineLivenessHandle {
    /// Record inbound activity (heartbeat or event) for coalesced liveness
    /// persistence without blocking the WebSocket read loop.
    pub fn touch(&self) {
        let should_notify = {
            let mut pending = self.pending.lock();
            let was_pending = std::mem::replace(&mut pending.heartbeat_pending, true);
            !was_pending && pending.last_flushed_at.elapsed() >= pending.flush_interval
        };
        if should_notify {
            self.notify.notify_one();
        }
    }

    /// Enqueue the latest Machine inventory snapshot for immediate off-loop
    /// persistence. Newer snapshots supersede older unflushed ones while
    /// preserving any pending `contradicted_deliveries` observation from an
    /// earlier `PluginInventory` frame.
    pub fn queue_inventory(
        &self,
        value: serde_json::Value,
        contradicted_deliveries: Option<ContradictedDeliveries>,
    ) -> u64 {
        let seq = {
            let mut pending = self.pending.lock();
            pending.queued_inventory_seq = pending.queued_inventory_seq.saturating_add(1);
            let seq = pending.queued_inventory_seq;
            pending.inventory = Some(PendingInventory { seq, value });
            if let Some(entries) = contradicted_deliveries {
                for (provider_id, observed) in entries {
                    pending.contradictions.insert(provider_id, observed);
                }
            }
            seq
        };
        self.notify.notify_one();
        seq
    }

    /// Returns the latest queued inventory sequence if it has not yet committed
    /// to storage, or `None` when storage is caught up.
    pub fn pending_inventory_seq(&self) -> Option<u64> {
        let queued = self.pending.lock().queued_inventory_seq;
        let committed = *self.committed_inventory_rx.borrow();
        (queued > committed).then_some(queued)
    }

    /// Wait until inventory sequence `target_seq` (or a newer revision from
    /// this same connection epoch) has committed to storage. Returns `false` if
    /// the connection ended or was fenced before committing.
    pub async fn wait_inventory_committed(&self, target_seq: u64) -> bool {
        let mut rx = self.committed_inventory_rx.clone();
        rx.wait_for(|committed| *committed >= target_seq)
            .await
            .is_ok()
    }
}

/// Spawn the per-connection liveness write worker and independent monotonic
/// revocation watchdog.
pub fn spawn(
    state: Arc<AppState>,
    store: Store,
    machine_id: &str,
    challenge_id: &str,
    connection: ConnectionToken,
    connected_runtime: Arc<RemoteRuntime>,
    writer_abort: tokio::task::AbortHandle,
) -> (MachineLivenessHandle, oneshot::Receiver<()>, LivenessTasks) {
    spawn_with_backend(
        Arc::new(LiveBackend {
            state,
            store,
            machine_id: machine_id.to_owned(),
            connection,
            connected_runtime,
            writer_abort,
        }),
        machine_id.to_owned(),
        challenge_id.to_owned(),
        LivenessTiming::default(),
    )
}

fn spawn_with_backend(
    backend: Arc<dyn LivenessBackend>,
    machine_id: String,
    challenge_id: String,
    timing: LivenessTiming,
) -> (MachineLivenessHandle, oneshot::Receiver<()>, LivenessTasks) {
    let now = Instant::now();
    let pending = Arc::new(Mutex::new(PendingLiveness::new(now, timing.flush_interval)));
    let notify = Arc::new(Notify::new());
    let (committed_inventory_tx, committed_inventory_rx) = watch::channel(0_u64);
    let handle = MachineLivenessHandle {
        pending: Arc::clone(&pending),
        notify: Arc::clone(&notify),
        committed_inventory_rx,
    };
    let (fenced_tx, fenced_rx) = oneshot::channel();
    let gate = Arc::new(LivenessGate::new(now, timing.fence_window, fenced_tx));

    let write_task = tokio::spawn(run_liveness_writes(LivenessWriteWorker {
        backend: Arc::clone(&backend),
        machine_id: machine_id.clone(),
        challenge_id: challenge_id.clone(),
        pending,
        notify,
        timing,
        gate: Arc::clone(&gate),
        committed_inventory_tx,
        retry_after: None,
    }));
    let revocation_task = tokio::spawn(run_revocation_watchdog(
        backend,
        machine_id,
        challenge_id,
        timing,
        gate,
    ));
    (
        handle,
        fenced_rx,
        LivenessTasks {
            write_task,
            revocation_task,
        },
    )
}

struct LivenessWriteWorker {
    backend: Arc<dyn LivenessBackend>,
    machine_id: String,
    challenge_id: String,
    pending: Arc<Mutex<PendingLiveness>>,
    notify: Arc<Notify>,
    timing: LivenessTiming,
    gate: Arc<LivenessGate>,
    committed_inventory_tx: watch::Sender<u64>,
    retry_after: Option<Instant>,
}

impl LivenessWriteWorker {
    /// Returns `true` when the connection is fenced and must stop.
    async fn flush_inventory(&mut self) -> bool {
        let next = {
            let mut guard = self.pending.lock();
            if self.retry_after.is_some_and(|d| Instant::now() < d) {
                None
            } else {
                guard
                    .inventory
                    .take()
                    .map(|inv| (inv, std::mem::take(&mut guard.contradictions)))
            }
        };
        let Some((inv, contradictions)) = next else {
            return false;
        };
        // Pair the DB commit with synchronous delivery-receipt invalidation on
        // a detached task so aborting the liveness worker on socket disconnect
        // during the commit or subsequent snapshot publish can never drop a
        // committed credential contradiction.
        let commit_backend = Arc::clone(&self.backend);
        let commit_machine = self.machine_id.clone();
        let commit_epoch = self.challenge_id.clone();
        let commit_value = inv.value.clone();
        let commit_contradictions: Option<ContradictedDeliveries> = (!contradictions.is_empty())
            .then(|| {
                contradictions
                    .iter()
                    .map(|(provider_id, observed)| (provider_id.clone(), observed.clone()))
                    .collect()
            });
        let commit_outcome = tokio::spawn(async move {
            let outcome = commit_backend
                .machine_seen(&commit_machine, &commit_epoch, Some(&commit_value))
                .await;
            if matches!(outcome, Ok(true))
                && let Some(contradicted) = commit_contradictions
            {
                commit_backend.apply_contradicted_deliveries(&commit_machine, &contradicted);
            }
            outcome
        })
        .await;
        let outcome = match commit_outcome {
            Ok(outcome) => outcome,
            Err(error) => Err(anyhow::anyhow!("inventory commit task failed: {error}")),
        };
        match outcome {
            Ok(true) => {
                let Some(now) = self.gate.confirm_or_fence(self.backend.as_ref()) else {
                    return true;
                };
                {
                    let mut guard = self.pending.lock();
                    guard.heartbeat_pending = false;
                    guard.last_flushed_at = now;
                }
                self.retry_after = None;
                let _ = self.committed_inventory_tx.send_replace(inv.seq);
                self.backend.publish_machine_snapshots().await;
                false
            }
            Ok(false) => {
                self.gate.fence_now(self.backend.as_ref());
                true
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    machine = %self.machine_id,
                    "updating Machine inventory failed; keeping connection and retrying"
                );
                let mut guard = self.pending.lock();
                if guard.inventory.is_none() {
                    guard.inventory = Some(inv);
                }
                for (provider_id, observed) in contradictions {
                    guard.contradictions.entry(provider_id).or_insert(observed);
                }
                self.retry_after = Some(Instant::now() + self.timing.retry_delay);
                false
            }
        }
    }

    /// Returns `true` when the connection is fenced and must stop.
    async fn flush_heartbeat(&mut self) -> bool {
        let due = {
            let mut guard = self.pending.lock();
            if guard.inventory.is_none()
                && guard.heartbeat_pending
                && guard.last_flushed_at.elapsed() >= self.timing.flush_interval
                && self.retry_after.is_none_or(|d| Instant::now() >= d)
            {
                guard.heartbeat_pending = false;
                true
            } else {
                false
            }
        };
        if !due {
            return false;
        }
        match self
            .backend
            .machine_seen(&self.machine_id, &self.challenge_id, None)
            .await
        {
            Ok(true) => {
                let Some(now) = self.gate.confirm_or_fence(self.backend.as_ref()) else {
                    return true;
                };
                self.pending.lock().last_flushed_at = now;
                self.retry_after = None;
                false
            }
            Ok(false) => {
                self.gate.fence_now(self.backend.as_ref());
                true
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    machine = %self.machine_id,
                    "refreshing Machine liveness failed; keeping connection"
                );
                self.pending.lock().heartbeat_pending = true;
                self.retry_after = Some(Instant::now() + self.timing.retry_delay);
                false
            }
        }
    }
}

async fn run_liveness_writes(mut worker: LivenessWriteWorker) {
    let mut flush_tick = tokio::time::interval(worker.timing.revocation_interval);
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    flush_tick.tick().await;
    loop {
        let retry_sleep = worker
            .retry_after
            .map(|d| tokio::time::sleep(d.saturating_duration_since(Instant::now())));
        tokio::select! {
            () = worker.notify.notified() => {}
            () = async {
                if let Some(sleep) = retry_sleep {
                    sleep.await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if worker.retry_after.is_some() => {
                worker.retry_after = None;
            }
            _ = flush_tick.tick() => {}
        }
        if worker.flush_inventory().await || worker.flush_heartbeat().await {
            return;
        }
    }
}

/// Independent monotonic revocation watchdog. Never waits behind inventory,
/// heartbeat, or snapshot publication awaits, and enforces a strict wall-clock
/// deadline so a stalled or slow database cannot extend a revoked Machine's
/// authorization window.
async fn run_revocation_watchdog(
    backend: Arc<dyn LivenessBackend>,
    machine_id: String,
    challenge_id: String,
    timing: LivenessTiming,
    gate: Arc<LivenessGate>,
) {
    let mut next_poll_at = Instant::now() + timing.revocation_interval;
    loop {
        let Some(deadline) = gate.deadline() else {
            return;
        };
        if gate.fence_if_expired(backend.as_ref()) {
            tracing::warn!(
                machine = %machine_id,
                window_ms = timing.fence_window.as_millis(),
                "Machine revocation fencing deadline reached; fencing connection"
            );
            return;
        }
        let wake_at = next_poll_at.min(deadline);
        let now = Instant::now();
        if wake_at > now {
            tokio::time::sleep_until(tokio::time::Instant::from_std(wake_at)).await;
        }
        let Some(deadline) = gate.deadline() else {
            return;
        };
        if gate.fence_if_expired(backend.as_ref()) {
            tracing::warn!(
                machine = %machine_id,
                window_ms = timing.fence_window.as_millis(),
                "Machine revocation fencing deadline reached; fencing connection"
            );
            return;
        }
        if Instant::now() < next_poll_at {
            continue;
        }
        match tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline),
            backend.connection_is_current(&machine_id, &challenge_id),
        )
        .await
        {
            Ok(Ok(true)) => {
                let Some(confirmed) = gate.confirm_or_fence(backend.as_ref()) else {
                    tracing::warn!(
                        machine = %machine_id,
                        window_ms = timing.fence_window.as_millis(),
                        "late revocation poll completed after deadline expired; fenced connection"
                    );
                    return;
                };
                next_poll_at = confirmed + timing.revocation_interval;
            }
            Ok(Ok(false)) => {
                gate.fence_now(backend.as_ref());
                return;
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    %error,
                    machine = %machine_id,
                    elapsed_ms = gate.elapsed_since_confirmed().as_millis(),
                    "checking Machine revocation failed"
                );
                if gate.fence_if_expired(backend.as_ref()) {
                    return;
                }
                next_poll_at = Instant::now() + timing.revocation_interval;
            }
            Err(_) => {
                if gate.fence_if_expired(backend.as_ref()) {
                    tracing::warn!(
                        machine = %machine_id,
                        window_ms = timing.fence_window.as_millis(),
                        "Machine revocation check stalled past fencing window; fencing connection"
                    );
                    return;
                }
                next_poll_at = Instant::now() + timing.revocation_interval;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct StubBackend {
        seen_results: Mutex<VecDeque<anyhow::Result<bool>>>,
        current_results: Mutex<VecDeque<anyhow::Result<bool>>>,
        persisted_inventories: Mutex<Vec<Option<ContradictedDeliveries>>>,
        seen_calls: Mutex<Vec<Option<serde_json::Value>>>,
        fenced_count: AtomicBool,
        hang_seen: AtomicBool,
        hang_current: AtomicBool,
        hang_publish: AtomicBool,
    }

    impl StubBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                seen_results: Mutex::new(VecDeque::new()),
                current_results: Mutex::new(VecDeque::new()),
                persisted_inventories: Mutex::new(Vec::new()),
                seen_calls: Mutex::new(Vec::new()),
                fenced_count: AtomicBool::new(false),
                hang_seen: AtomicBool::new(false),
                hang_current: AtomicBool::new(false),
                hang_publish: AtomicBool::new(false),
            })
        }
    }

    impl LivenessBackend for StubBackend {
        fn machine_seen<'a>(
            &'a self,
            _machine_id: &'a str,
            _connection_epoch: &'a str,
            inventory: Option<&'a serde_json::Value>,
        ) -> BoxFuture<'a, anyhow::Result<bool>> {
            self.seen_calls.lock().push(inventory.cloned());
            if self.hang_seen.load(Ordering::Acquire) {
                return Box::pin(std::future::pending());
            }
            let result = self.seen_results.lock().pop_front().unwrap_or(Ok(true));
            Box::pin(async move { result })
        }

        fn connection_is_current<'a>(
            &'a self,
            _machine_id: &'a str,
            _connection_epoch: &'a str,
        ) -> BoxFuture<'a, anyhow::Result<bool>> {
            if self.hang_current.load(Ordering::Acquire) {
                return Box::pin(std::future::pending());
            }
            let result = self.current_results.lock().pop_front().unwrap_or(Ok(true));
            Box::pin(async move { result })
        }

        fn apply_contradicted_deliveries(
            &self,
            _machine_id: &str,
            contradicted_deliveries: &ContradictedDeliveries,
        ) {
            self.persisted_inventories
                .lock()
                .push(Some(contradicted_deliveries.clone()));
        }

        fn publish_machine_snapshots(&self) -> BoxFuture<'_, ()> {
            if self.hang_publish.load(Ordering::Acquire) {
                return Box::pin(std::future::pending());
            }
            Box::pin(async {})
        }

        fn fence_connection(&self) {
            self.fenced_count.store(true, Ordering::Release);
        }
    }

    fn fast_timing() -> LivenessTiming {
        LivenessTiming {
            flush_interval: Duration::from_millis(20),
            revocation_interval: Duration::from_millis(20),
            retry_delay: Duration::from_millis(20),
            fence_window: Duration::from_millis(80),
        }
    }

    #[test]
    fn queue_inventory_coalesces_payload_and_preserves_contradicted_deliveries() {
        let pending = Arc::new(Mutex::new(PendingLiveness::new(
            Instant::now(),
            LIVENESS_FLUSH_INTERVAL,
        )));
        let (_tx, rx) = watch::channel(0_u64);
        let handle = MachineLivenessHandle {
            pending: Arc::clone(&pending),
            notify: Arc::new(Notify::new()),
            committed_inventory_rx: rx,
        };
        let delivery = ObservedDelivery {
            delivery: crate::provider_service::Delivery {
                generation: 1,
                enrollment: "enr-1".into(),
            },
            revision: 1,
        };
        let seq1 = handle.queue_inventory(
            serde_json::json!({"v": 1}),
            Some(vec![("codex".into(), delivery.clone())]),
        );
        let seq2 = handle.queue_inventory(serde_json::json!({"v": 2}), Some(Vec::new()));
        assert_eq!(seq1, 1);
        assert_eq!(seq2, 2);
        assert_eq!(handle.pending_inventory_seq(), Some(2));
        let mut guard = pending.lock();
        let stored = guard.inventory.take().expect("queued inventory");
        assert_eq!(stored.seq, 2);
        assert_eq!(stored.value, serde_json::json!({"v": 2}));
        assert_eq!(guard.contradictions.get("codex"), Some(&delivery));
    }

    #[tokio::test]
    async fn transient_liveness_and_inventory_db_errors_keep_connection_and_retry() {
        let backend = StubBackend::new();
        backend
            .seen_results
            .lock()
            .push_back(Err(anyhow::anyhow!("database is locked")));
        backend.seen_results.lock().push_back(Ok(true));
        backend
            .seen_results
            .lock()
            .push_back(Err(anyhow::anyhow!("database is locked")));
        backend.seen_results.lock().push_back(Ok(true));

        let (handle, mut fenced_rx, tasks) = spawn_with_backend(
            Arc::clone(&backend) as Arc<dyn LivenessBackend>,
            "ovh".into(),
            "epoch-1".into(),
            fast_timing(),
        );

        let seq = handle.queue_inventory(serde_json::json!({"v": 1}), None);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), handle.wait_inventory_committed(seq))
                .await
                .expect("inventory commits after transient retry")
        );
        assert!(handle.pending_inventory_seq().is_none());
        assert!(
            fenced_rx.try_recv().is_err(),
            "transient DB error must not fence healthy Machine connection"
        );
        assert!(!backend.fenced_count.load(Ordering::Acquire));

        handle.touch();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(fenced_rx.try_recv().is_err());
        assert!(
            backend
                .seen_calls
                .lock()
                .iter()
                .filter(|c| c.is_none())
                .count()
                >= 2
        );
        tasks.abort();
    }

    #[tokio::test]
    async fn revocation_fences_immediately_even_while_inventory_write_is_stalled() {
        let backend = StubBackend::new();
        backend.hang_seen.store(true, Ordering::Release);
        backend.current_results.lock().push_back(Ok(false));

        let (handle, fenced_rx, tasks) = spawn_with_backend(
            Arc::clone(&backend) as Arc<dyn LivenessBackend>,
            "ovh".into(),
            "epoch-revoked".into(),
            fast_timing(),
        );
        let seq = handle.queue_inventory(serde_json::json!({"v": 1}), None);
        tokio::time::timeout(Duration::from_secs(1), fenced_rx)
            .await
            .expect("revocation watchdog must fence independently of stalled inventory write")
            .expect("fenced signal sent");
        assert!(
            backend.fenced_count.load(Ordering::Acquire),
            "connection token must be retired immediately on fence"
        );
        tasks.abort();
        assert!(
            !handle.wait_inventory_committed(seq).await,
            "uncommitted inventory waiter must resolve false once tasks abort"
        );
    }

    #[tokio::test]
    async fn hung_revocation_query_fences_at_monotonic_deadline() {
        let backend = StubBackend::new();
        backend.hang_current.store(true, Ordering::Release);

        let (_handle, fenced_rx, tasks) = spawn_with_backend(
            Arc::clone(&backend) as Arc<dyn LivenessBackend>,
            "ovh".into(),
            "epoch-hung".into(),
            fast_timing(),
        );
        tokio::time::timeout(Duration::from_secs(1), fenced_rx)
            .await
            .expect("hung DB query must still fence at monotonic deadline")
            .expect("fenced signal sent");
        assert!(backend.fenced_count.load(Ordering::Acquire));
        tasks.abort();
    }

    #[tokio::test]
    async fn stalled_poll_does_not_falsely_fence_after_write_refreshes_confirmation() {
        let backend = StubBackend::new();
        backend.hang_current.store(true, Ordering::Release);
        let timing = LivenessTiming {
            flush_interval: Duration::from_millis(15),
            revocation_interval: Duration::from_millis(15),
            retry_delay: Duration::from_millis(15),
            fence_window: Duration::from_millis(80),
        };
        let (handle, mut fenced_rx, tasks) = spawn_with_backend(
            Arc::clone(&backend) as Arc<dyn LivenessBackend>,
            "ovh".into(),
            "epoch-healthy".into(),
            timing,
        );
        for v in 1..=4 {
            tokio::time::sleep(Duration::from_millis(35)).await;
            let seq = handle.queue_inventory(serde_json::json!({"v": v}), None);
            assert!(handle.wait_inventory_committed(seq).await);
        }
        assert!(
            fenced_rx.try_recv().is_err() && !backend.fenced_count.load(Ordering::Acquire),
            "successful liveness writes must refresh the deadline and prevent false fencing on a slow poll"
        );
        tasks.abort();
    }

    #[test]
    fn late_positive_confirmation_after_deadline_fences_instead_of_extending() {
        let backend = StubBackend::new();
        let (tx, mut rx) = oneshot::channel();
        let start = Instant::now();
        let window = Duration::from_millis(50);
        let gate = LivenessGate::new(start, window, tx);
        // Confirmation at/after deadline must fence instead of resetting the clock.
        assert!(!gate.confirm_or_fence_at(start + window, backend.as_ref()));
        assert!(backend.fenced_count.load(Ordering::Acquire));
        assert!(rx.try_recv().is_ok());
        assert!(gate.deadline().is_none());
        // Even an earlier-timestamped confirmation cannot clear fenced state.
        assert!(!gate.confirm_or_fence_at(start + Duration::from_millis(10), backend.as_ref()));
    }

    #[tokio::test]
    async fn disconnect_abort_during_snapshot_publish_still_applies_committed_contradictions() {
        let backend = StubBackend::new();
        backend.hang_publish.store(true, Ordering::Release);
        let delivery = ObservedDelivery {
            delivery: crate::provider_service::Delivery {
                generation: 4,
                enrollment: "enr-4".into(),
            },
            revision: 9,
        };
        let (handle, _fenced_rx, tasks) = spawn_with_backend(
            Arc::clone(&backend) as Arc<dyn LivenessBackend>,
            "ovh".into(),
            "epoch-contradict".into(),
            fast_timing(),
        );
        let seq = handle.queue_inventory(
            serde_json::json!({"providers": []}),
            Some(vec![("antigravity".into(), delivery.clone())]),
        );
        // Wait until the DB commit succeeded (while publish_machine_snapshots hangs).
        assert!(
            tokio::time::timeout(Duration::from_secs(1), handle.wait_inventory_committed(seq))
                .await
                .expect("inventory commit signaled")
        );
        // Abort liveness tasks as a socket disconnect does during publish().await.
        tasks.abort();
        let applied = backend.persisted_inventories.lock().clone();
        assert_eq!(
            applied,
            vec![Some(vec![("antigravity".to_owned(), delivery)])],
            "committed credential contradictions must be invalidated before cancellable snapshot publication"
        );
    }
}
