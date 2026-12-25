//! A Provider reload whose connection ended before the Machine answered.
//!
//! Its commands went with the connection, and nobody sends them again. What the
//! Machine has decides then: the new worker is taken like any other, the old one
//! is kept, and without either the session is stopped. Nothing is started or
//! replaced here.
use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

use super::{Arc, Mutex, Ordering, Shared, Status, WorkerSnapshot, WorkerState, startup_watch};

/// How long a stop that may have arrived can still replace the old worker, or
/// start the new one: the Machine drops what waits when the connection ends, and
/// bounds the rest at its worker ready timeout.
const SETTLED: Duration = startup_watch::STALL;

#[derive(Default)]
pub(super) struct Interrupted {
    /// Since when this connection leaves each of them alone.
    since: Mutex<HashMap<String, Instant>>,
    /// The worker whose release is not the one of its session any more. It is
    /// not projected, so nothing else remembers it.
    declined: Mutex<HashMap<String, WorkerSnapshot>>,
}

/// The last word of the Machine about a worker, and whether it was declined.
pub(super) fn note(shared: &Shared, worker: &WorkerSnapshot, declined: bool) {
    let id = &worker.session_id;
    let keep = declined && shared.hub.has_provider_reload_rollback(id);
    let mut declined = shared.interrupted_reloads.declined.lock();
    if keep {
        declined.insert(id.clone(), worker.clone());
    } else {
        declined.remove(id);
    }
}

pub(super) async fn settle(shared: &Arc<Shared>, now: Instant) {
    let reloads = (shared.hub).starting_provider_reloads(shared.machine_id.as_deref());
    let watch = &shared.interrupted_reloads;
    (watch.since.lock()).retain(|id, _| reloads.iter().any(|(one, _)| one == id));
    (watch.declined.lock()).retain(|id, _| reloads.iter().any(|(one, _)| one == id));
    for (id, stop_left) in reloads {
        // Whatever goes on meanwhile is newer than this look at it.
        let seen = shared.hub.status_revision(&id);
        if seen.is_none_or(|(status, _)| status != Status::Starting) {
            continue;
        }
        let cached = shared.workers.lock().get(&id).cloned();
        let taken = |worker: &WorkerSnapshot| shared.hub.matches_runtime_snapshot_binding(worker);
        let under_way = shared.resetting.lock().contains(&id)
            || (shared.pending.lock().values()).any(|one| one.session_id() == Some(&id));
        if under_way || cached.as_ref().is_some_and(taken) {
            watch.since.lock().remove(&id);
            continue;
        }
        let since = *watch.since.lock().entry(id.clone()).or_insert(now);
        let waited = now.duration_since(since);
        let old = watch.declined.lock().get(&id).cloned().or(cached);
        let old = old.filter(|worker| {
            worker.has_connected_owner()
                && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
        });
        // An old worker that is refused all the same does not hold it forever.
        if let Some(worker) = old.filter(|_| waited < 2 * SETTLED) {
            if (shared.hub.give_up_reload_stop(&id, waited >= SETTLED)).await {
                tracing::warn!(session = %id, stop_left, "keeping the worker of an interrupted Provider reload");
                // The pump alone projects, with the complete admission.
                let protocol = shared.protocol.load(Ordering::Acquire);
                let observed = (worker, protocol, true);
                (shared.pending_inventory.lock()).insert(id, observed);
                let _ = shared.notify.send(());
            }
        } else if !stop_left || waited >= SETTLED {
            tracing::warn!(session = %id, stop_left, "an interrupted Provider reload left no worker");
            (shared.hub).set_status_if_revision(&id, seen, Status::Exited, None);
        }
    }
}
