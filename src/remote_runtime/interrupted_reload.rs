//! A Provider reload whose connection ended before the Machine answered.
//!
//! Its commands went with the connection, and nobody sends them again. What the
//! Machine has decides then. The new worker is taken like any other. The old one
//! gets its release back once no stop can reach it any more. Any other live worker
//! is waited for, and the session says so: a person can end that with a reload.
//! Only when the Machine has named no worker for as long as anything can take is the
//! session stopped: one that is missing may still run, as after a restart of the
//! broker, and registers again by itself. Nothing is started or replaced here.
//!
//! The pump alone runs this, in one step and between two frames, so it sees what
//! the Machine said on this connection and nothing older.
use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

use super::{Arc, Mutex, Ordering, Shared, Status, WorkerSnapshot, WorkerState, startup_watch};
use crate::core::wait_reason;

/// How long a stop that may have arrived can still replace the old worker, or
/// start the new one: the Machine drops what waits when the connection ends, and
/// bounds the rest at its worker ready timeout.
const SETTLED: Duration = startup_watch::STALL;

#[derive(Default)]
pub(super) struct Interrupted {
    /// Asks the pump for a look, as if this time had passed already.
    asked: Mutex<Option<Duration>>,
    /// The worker the Machine last named for each session on this connection,
    /// whether it was admitted or not. None that has ended.
    live: Mutex<HashMap<String, WorkerSnapshot>>,
    /// Workers that may still repeat something on this connection.
    pub(super) quiet: super::repeats::Quiet,
}

impl Interrupted {
    pub(super) fn ask(&self, later: Duration) {
        let mut asked = self.asked.lock();
        *asked = Some(asked.unwrap_or_default().max(later));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn asked(&self) -> bool {
        self.asked.lock().is_some()
    }

    /// What the Machine said ends with its connection.
    pub(super) fn disconnected(&self) {
        self.live.lock().clear();
        self.quiet.disconnected();
    }
}

fn is_live(worker: &WorkerSnapshot) -> bool {
    worker.has_connected_owner()
        && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
}

/// The Machine named this worker. Noted before anything judges it.
pub(super) fn named(shared: &Shared, worker: &WorkerSnapshot) {
    let id = &worker.session_id;
    let mut live = shared.interrupted_reloads.live.lock();
    if is_live(worker) {
        live.insert(id.clone(), worker.clone());
    } else {
        live.remove(id);
    }
}

/// The live worker of `id`. What was admitted also follows its events.
fn live_worker(shared: &Shared, id: &str) -> Option<WorkerSnapshot> {
    let admitted = shared.workers.lock().get(id).cloned();
    let named = shared.interrupted_reloads.live.lock().get(id).cloned();
    match (named, admitted) {
        (Some(named), Some(admitted)) if named.worker_epoch != admitted.worker_epoch => Some(named),
        (named, admitted) => admitted.or(named),
    }
    .filter(is_live)
}

/// How long one connection leaves each session alone.
#[derive(Default)]
pub(super) struct Waits(HashMap<String, Wait>);

struct Wait {
    since: Instant,
    /// It did already what it can when the time was over.
    tried: bool,
    /// Since when no look found a live worker.
    gone: Option<Instant>,
}

/// Look at the interrupted reloads if somebody asked for it.
pub(super) fn settle_when_asked(shared: &Arc<Shared>, waits: &mut Waits) {
    let mut asked = shared.interrupted_reloads.asked.lock();
    if let Some(later) = *asked {
        // A later connection is newer than anything this one knows.
        let fenced = shared.projection_fence.lock();
        if !*fenced && !shared.shutdown.load(Ordering::Acquire) {
            settle(shared, waits, Instant::now() + later);
        }
        *asked = None;
    }
}

fn settle(shared: &Arc<Shared>, waits: &mut Waits, now: Instant) {
    let reloads = (shared.hub).starting_provider_reloads(shared.machine_id.as_deref());
    (waits.0).retain(|id, _| reloads.iter().any(|reload| reload.session_id == *id));
    for reload in reloads {
        let id = &reload.session_id;
        let seen = shared.hub.status_revision(id);
        let worker = live_worker(shared, id);
        let taken = |worker: &WorkerSnapshot| {
            let admitted = shared.workers.lock().contains_key(id);
            admitted && shared.hub.matches_runtime_snapshot_binding(worker)
        };
        if under_way(shared, id) || worker.as_ref().is_some_and(taken) {
            waits.0.remove(id);
            continue;
        }
        let wait = waits.0.entry(id.clone()).or_insert(Wait {
            since: now,
            tried: false,
            gone: None,
        });
        let over = now.duration_since(wait.since) >= SETTLED;
        let nothing_left = std::mem::replace(&mut wait.tried, over);
        wait.gone = worker.is_none().then(|| wait.gone.unwrap_or(now));
        let gone = (wait.gone).is_some_and(|since| now.duration_since(since) >= SETTLED);
        match worker {
            None if gone && !reload.undoing => {
                stop(shared, id, seen);
                continue;
            }
            // It passes the complete admission again. That also reads back an
            // undo whose answer never came.
            Some(worker) if reload.undoing || shared.hub.give_up_reload_stop(&worker, over) => {
                let protocol = shared.protocol.load(Ordering::Acquire);
                (shared.pending_inventory.lock())
                    .entry(id.clone())
                    .or_insert((worker, protocol, true));
                let _ = shared.notify.send(());
            }
            _ => {}
        }
        if nothing_left {
            let other =
                live_worker(shared, id).is_some_and(|one| shared.hub.runs_other_release(&one));
            let why = if other {
                wait_reason::OTHER_RELEASE
            } else {
                wait_reason::UNCLEAR_RELOAD
            };
            unless_asked(shared, id, || shared.hub.say_start_waits(id, seen, why));
        }
    }
}

/// Whether something will still say how this session goes on.
fn under_way(shared: &Shared, id: &str) -> bool {
    shared.resetting.lock().contains(id)
        || shared.pending_inventory.lock().contains_key(id)
        || shared.pending_worker_events.lock().contains_key(id)
        || (shared.pending.lock().values()).any(|one| one.session_id() == Some(id))
}

/// Change the status of `id` unless a command of it is under way. A reset takes
/// `resetting` before anything else, so none can begin between the last look and
/// the new status.
fn unless_asked(shared: &Shared, id: &str, change: impl FnOnce()) {
    let resetting = shared.resetting.lock();
    let asked = (shared.pending.lock().values()).any(|one| one.session_id() == Some(id));
    if !asked && !resetting.contains(id) {
        change();
    }
}

/// The Machine has no worker for `id`.
fn stop(shared: &Shared, id: &str, seen: Option<(Status, u64)>) {
    unless_asked(shared, id, || {
        tracing::warn!(session = %id, "an interrupted Provider reload left no worker");
        (shared.hub).set_status_if_revision(id, seen, Status::Exited, None);
    });
}

#[cfg(test)]
mod tests;
