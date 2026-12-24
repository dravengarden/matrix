//! Process-local write-behind admission. Every accepted intent has one FIFO
//! owner; closing admission drains that owner instead of cancelling send tasks.
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use parking_lot::Mutex;
use tokio::sync::{Notify, mpsc::error::TryRecvError};

use super::{Event, StoreWrite, estimated_store_write_bytes};

pub const NORMAL_BYTES: usize = 8 * 1024 * 1024;
const RESERVED_BYTES: usize = 256 * 1024;
const RESERVED_SLOTS: usize = 64;
// The local runtime's 32 MiB frame needs room for decoded-envelope overhead.
// This is one slot, not one allowance per producer, session or queue item.
const MAX_SINGLE_BYTES: usize = 2 * crate::runtime_wire::MAX_FRAME_BYTES;

#[derive(Debug, Default)]
pub struct PersistenceHealth {
    pending: AtomicUsize,
    pending_bytes: AtomicUsize,
    dropped: AtomicU64,
    failed_batches: AtomicU64,
    retained_items: AtomicUsize,
    retained_bytes: AtomicUsize,
    limited_lanes: AtomicUsize,
    degraded: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl PersistenceHealth {
    #[must_use]
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn failed_batches(&self) -> u64 {
        self.failed_batches.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn is_healthy(&self) -> bool {
        !self.degraded.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    pub fn set_writer_backlog(&self, items: usize, bytes: usize, limited_lanes: usize) {
        self.retained_items.store(items, Ordering::Relaxed);
        self.retained_bytes.store(bytes, Ordering::Relaxed);
        self.limited_lanes.store(limited_lanes, Ordering::Relaxed);
    }

    #[must_use]
    pub fn writer_backlog_prometheus(&self) -> String {
        format!(
            "# TYPE cowboy_persistence_retained_items gauge\ncowboy_persistence_retained_items {}\n# TYPE cowboy_persistence_retained_bytes gauge\ncowboy_persistence_retained_bytes {}\n# TYPE cowboy_persistence_limited_lanes gauge\ncowboy_persistence_limited_lanes {}\n",
            self.retained_items.load(Ordering::Relaxed),
            self.retained_bytes.load(Ordering::Relaxed),
            self.limited_lanes.load(Ordering::Relaxed)
        )
    }

    pub fn mark_failed_batch(&self) {
        self.failed_batches.fetch_add(1, Ordering::Relaxed);
        self.degraded.store(true, Ordering::Relaxed);
        *self.last_error.lock() = Some("database write retries exhausted".to_owned());
    }

    pub fn writer_terminated(&self, reason: &'static str) {
        self.degraded.store(true, Ordering::Relaxed);
        *self.last_error.lock() = Some(reason.to_owned());
    }

    fn rejected(&self, reason: &'static str, count: usize) {
        self.dropped.fetch_add(count as u64, Ordering::Relaxed);
        self.degraded.store(true, Ordering::Relaxed);
        *self.last_error.lock() = Some(reason.to_owned());
        tracing::error!(reason, count, "persistence admission rejected intents");
    }

    fn queued(&self, bytes: usize) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        self.pending_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    fn consumed(&self, bytes: usize) {
        self.pending.fetch_sub(1, Ordering::Relaxed);
        self.pending_bytes.fetch_sub(bytes, Ordering::Relaxed);
    }
}

impl StoreWrite {
    /// Identity for acknowledgement/quarantine routing; not necessarily the
    /// complete ordering dependency (lineage and topology can be global).
    #[must_use]
    pub fn persistence_session_id(&self) -> Option<&str> {
        match self {
            StoreWrite::InsertSession(meta)
            | StoreWrite::ReloadProvider(meta)
            | StoreWrite::ReloadProviderWithRollback { meta, .. }
            | StoreWrite::RollbackProvider { meta, .. } => Some(&meta.id),
            StoreWrite::AppendEvent(env) => Some(&env.session_id),
            StoreWrite::RecordOccurrence(occ) => Some(&occ.session_id),
            StoreWrite::UpdateStatus { session_id, .. }
            | StoreWrite::RecordSessionError { session_id, .. }
            | StoreWrite::UpdateTitle { session_id, .. }
            | StoreWrite::UpdateCwd { session_id, .. }
            | StoreWrite::SetAgentSessionId { session_id, .. }
            | StoreWrite::ClearAgentSession { session_id, .. }
            | StoreWrite::UpdateConfigOptions { session_id, .. }
            | StoreWrite::UpdateConfigPreferences { session_id, .. }
            | StoreWrite::UpdateSessionUsage { session_id, .. }
            | StoreWrite::ClearEvents { session_id, .. }
            | StoreWrite::DeleteSession(session_id)
            | StoreWrite::FreezeLineagePrefix { session_id, .. }
            | StoreWrite::UpdatePending { session_id, .. }
            | StoreWrite::MarkReloadStopAttempted { session_id, .. }
            | StoreWrite::UpdatePendingInFlight { session_id, .. }
            | StoreWrite::MutateInFlightPrompts { session_id, .. }
            | StoreWrite::UpdateMobileReviewState { session_id, .. }
            | StoreWrite::UpsertWakeup { session_id, .. }
            | StoreWrite::DeleteWakeup { session_id }
            | StoreWrite::Moved { session_id, .. } => Some(session_id),
            StoreWrite::RecordTurnCompletion(row) => Some(&row.session_id),
            StoreWrite::PutSetting { key, .. } => super::settings_keys::session_setting_id(key),
            StoreWrite::Barrier { session_id, .. } => session_id.as_deref(),
            StoreWrite::UpdateWorkspaceOrder { .. }
            | StoreWrite::UpdateSessionOrder { .. }
            | StoreWrite::ReplaceSessionFolders { .. }
            | StoreWrite::UpdateSessionPlacement { .. }
            | StoreWrite::SetSessionsTrashed { .. } => None,
        }
    }

    /// A proven individual Session lane. All other writes retain their
    /// global ordering fence, including ancestor-dependent inserts.
    #[must_use]
    pub fn persistence_ordering_lane(&self) -> Option<&str> {
        use super::settings_keys as keys;
        match self {
            Self::InsertSession(meta)
                if meta.parent_session_id.is_some()
                    || meta.forked_from.is_some()
                    || meta.continued_from.is_some()
                    || meta.sidebar_parent_id.is_some() =>
            {
                None
            }
            // Deletion and relationship settings affect topology, not just
            // the identity embedded in the setting key.
            Self::DeleteSession(_) => None,
            Self::PutSetting { key, .. }
                if [
                    keys::SESSION_CONTINUED_FROM_PREFIX,
                    keys::SESSION_SPAWNED_FROM_PREFIX,
                    keys::SESSION_CREATED_BY_PREFIX,
                    keys::SESSION_CONTEXT_CARRIER_PREFIX,
                    keys::SESSION_CONTEXT_PREFIX,
                    keys::SESSION_SUBAGENT_PARENT_PREFIX,
                    keys::SESSION_FORK_PREFIX,
                    keys::SESSION_TRASHED_WITH_PREFIX,
                    keys::SESSION_TRASH_KEPT_PREFIX,
                    keys::SESSION_SIDEBAR_DETACHED_PREFIX,
                ]
                .iter()
                .any(|prefix| key.starts_with(prefix)) =>
            {
                None
            }
            // It says that the ledger does not take the rows of its session, so it
            // cannot wait behind them.
            Self::PutSetting { key, .. } if key.starts_with(keys::SESSION_OUTPUT_PAUSE_PREFIX) => {
                None
            }
            _ => self.persistence_session_id(),
        }
    }
}

impl super::Hub {
    /// Clone handle to the FIFO store-write acknowledgement registry.
    /// Does not retain `store_tx`, so holding it inside `run_store_writer` never
    /// creates a shutdown reference cycle.
    #[must_use]
    pub fn store_ack_sink(&self) -> super::StoreAckSink {
        self.inner.store_acks.clone()
    }

    /// Whether a durable store writer is wired to this `Hub`.
    #[must_use]
    pub fn has_store_writer(&self) -> bool {
        self.inner.store_tx.is_some()
    }
}

enum Charge {
    Normal,
    Reserved,
    Oversized,
}

struct Entry {
    write: StoreWrite,
    bytes: usize,
    charge: Charge,
}

#[derive(Default)]
struct State {
    entries: VecDeque<Entry>,
    normal_bytes: usize,
    reserved_bytes: usize,
    oversized: bool,
    closed: bool,
    limited_lanes: HashSet<String>,
}

impl State {
    fn charge(
        &self,
        bytes: usize,
        critical: bool,
        capacity: usize,
    ) -> Result<Charge, &'static str> {
        if self.closed {
            return Err("persistence admission closed");
        }
        let slots = capacity.saturating_add(if critical { RESERVED_SLOTS } else { 0 });
        if self.entries.len() >= slots {
            return Err("persistence queue count budget exhausted");
        }
        if bytes > MAX_SINGLE_BYTES {
            return Err("persistence intent exceeds single-item budget");
        }
        if bytes > NORMAL_BYTES {
            return if self.oversized {
                Err("persistence oversized slot occupied")
            } else {
                Ok(Charge::Oversized)
            };
        }
        if self.normal_bytes.saturating_add(bytes) <= NORMAL_BYTES {
            return Ok(Charge::Normal);
        }
        if critical && self.reserved_bytes.saturating_add(bytes) <= RESERVED_BYTES {
            return Ok(Charge::Reserved);
        }
        Err("persistence queue byte budget exhausted")
    }

    fn limited_lane_full(&self, write: &StoreWrite, bytes: usize, capacity: usize) -> bool {
        let Some(id) = write
            .persistence_ordering_lane()
            .filter(|id| self.limited_lanes.contains(*id))
        else {
            return false;
        };
        let (count, queued_bytes) = self
            .entries
            .iter()
            .filter(|entry| entry.write.persistence_ordering_lane() == Some(id))
            .fold((0usize, 0usize), |(count, sum), entry| {
                (count + 1, sum.saturating_add(entry.bytes))
            });
        count >= (capacity / 2).max(1) || queued_bytes.saturating_add(bytes) > NORMAL_BYTES / 2
    }

    /// Leave accepted intents for a saturated lane charged in the channel.
    /// An independent lane may pass them, but an unconsumed global write
    /// never passes an earlier deferred intent.
    fn ready_index(&self) -> Option<usize> {
        if self.closed || self.limited_lanes.is_empty() {
            return (!self.entries.is_empty()).then_some(0);
        }
        for (index, entry) in self.entries.iter().enumerate() {
            match entry.write.persistence_ordering_lane() {
                Some(id) if self.limited_lanes.contains(id) => {}
                Some(_) => return Some(index),
                None => return (index == 0).then_some(0),
            }
        }
        None
    }

    fn push(&mut self, entry: Entry) {
        match entry.charge {
            Charge::Normal => self.normal_bytes += entry.bytes,
            Charge::Reserved => self.reserved_bytes += entry.bytes,
            Charge::Oversized => self.oversized = true,
        }
        self.entries.push_back(entry);
    }

    fn pop(&mut self, health: &PersistenceHealth) -> Option<StoreWrite> {
        self.pop_at(0, health)
    }

    fn pop_at(&mut self, index: usize, health: &PersistenceHealth) -> Option<StoreWrite> {
        let entry = self.entries.remove(index)?;
        match entry.charge {
            Charge::Normal => self.normal_bytes -= entry.bytes,
            Charge::Reserved => self.reserved_bytes -= entry.bytes,
            Charge::Oversized => self.oversized = false,
        }
        health.consumed(entry.bytes);
        Some(entry.write)
    }
}

struct Shared {
    state: Mutex<State>,
    ready: Notify,
    health: Arc<PersistenceHealth>,
    senders: AtomicUsize,
    capacity: usize,
}

pub struct StoreSink {
    shared: Arc<Shared>,
}

pub struct StoreReceiver {
    shared: Arc<Shared>,
}

/// Close the existing queue even if its receiver is waiting inside a write.
pub struct StoreAdmission(Arc<Shared>);

impl StoreAdmission {
    pub fn close(&self) {
        self.0.state.lock().closed = true;
        self.0.ready.notify_one();
    }
}

impl StoreSink {
    #[must_use]
    pub fn channel(capacity: usize, health: Arc<PersistenceHealth>) -> (Self, StoreReceiver) {
        assert!(capacity > 0, "persistence queue capacity must be nonzero");
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            ready: Notify::new(),
            health,
            senders: AtomicUsize::new(1),
            capacity,
        });
        (
            Self {
                shared: shared.clone(),
            },
            StoreReceiver { shared },
        )
    }

    /// Whether the queue is far enough from its limits for all rows of an event
    /// of this size. Who can wait asks first, because a write that does not fit
    /// is lost.
    pub(super) fn has_headroom(&self, bytes: usize) -> bool {
        let state = self.shared.state.lock();
        let used = state.normal_bytes;
        let fits = if bytes > NORMAL_BYTES / 4 {
            used == 0 && !state.oversized
        } else {
            used <= NORMAL_BYTES / 2
        };
        state.closed || (fits && state.entries.len() <= self.shared.capacity / 2)
    }

    pub fn send(&self, write: StoreWrite) -> bool {
        let bytes = estimated_store_write_bytes(&write);
        let mut state = self.shared.state.lock();
        let admission = if state.limited_lane_full(&write, bytes, self.shared.capacity) {
            Err("persistence dependency lane budget exhausted")
        } else {
            state.charge(bytes, is_critical(&write), self.shared.capacity)
        };
        let charge = match admission {
            Ok(charge) => charge,
            Err(reason) => {
                // Coordinates aid incident investigation without logging any
                // event, prompt, setting value, attachment or credential.
                if let StoreWrite::AppendEvent(envelope) = &write {
                    tracing::error!(session_id = %envelope.session_id, seq = envelope.seq,
                        bytes, reason, "persistence event was not admitted");
                }
                self.shared.health.rejected(reason, 1);
                return false;
            }
        };
        self.shared.health.queued(bytes);
        state.push(Entry {
            write,
            bytes,
            charge,
        });
        drop(state);
        self.shared.ready.notify_one();
        true
    }
}

impl Clone for StoreSink {
    fn clone(&self) -> Self {
        self.shared.senders.fetch_add(1, Ordering::Relaxed);
        Self {
            shared: self.shared.clone(),
        }
    }
}

impl Drop for StoreSink {
    fn drop(&mut self) {
        if self.shared.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.state.lock().closed = true;
            self.shared.ready.notify_one();
        }
    }
}

impl StoreReceiver {
    pub fn admission(&self) -> StoreAdmission {
        StoreAdmission(self.shared.clone())
    }

    pub fn close(&mut self) {
        self.admission().close();
    }

    pub fn try_recv(&mut self) -> Result<StoreWrite, TryRecvError> {
        let mut state = self.shared.state.lock();
        state.pop(&self.shared.health).ok_or(if state.closed {
            TryRecvError::Disconnected
        } else {
            TryRecvError::Empty
        })
    }

    /// The persistence writer parks saturated lanes without discarding
    /// their accepted intents or starving other lanes' channel capacity.
    pub fn set_limited_lanes(&mut self, lanes: HashSet<String>) {
        self.shared.state.lock().limited_lanes = lanes;
    }

    pub async fn recv_ready(&mut self) -> Option<StoreWrite> {
        let shared = Arc::clone(&self.shared);
        loop {
            let ready = shared.ready.notified();
            {
                let mut state = shared.state.lock();
                if let Some(index) = state.ready_index() {
                    return state.pop_at(index, &shared.health);
                }
                if state.closed && state.entries.is_empty() {
                    return None;
                }
            }
            ready.await;
        }
    }

    pub async fn recv(&mut self) -> Option<StoreWrite> {
        let shared = Arc::clone(&self.shared);
        loop {
            // One receiver only. notify_one retains a permit when send/close
            // races this empty check, so cancellation cannot lose a wakeup.
            let ready = shared.ready.notified();
            match self.try_recv() {
                Ok(write) => return Some(write),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {}
            }
            ready.await;
        }
    }
}

impl Drop for StoreReceiver {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.closed = true;
        let count = state.entries.len();
        while state.pop(&self.shared.health).is_some() {}
        if count > 0 {
            self.shared
                .health
                .rejected("persistence receiver dropped before drain", count);
        }
    }
}

fn is_critical(write: &StoreWrite) -> bool {
    !matches!(
        write,
        StoreWrite::AppendEvent(super::Envelope {
            event: Event::Update { .. },
            ..
        })
    )
}

#[cfg(test)]
mod tests;
