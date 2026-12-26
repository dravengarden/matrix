//! A Machine that connects reports its idle workers first, and then repeats the
//! events that no Controller acknowledged. The end of a turn can be among them.

use super::{Shared, WorkerSnapshot};

/// Whether the worker has reported events that are not here yet. Which of them
/// were acknowledged is unknown after a restart, unless the ledger has them.
pub(super) fn pending(shared: &Shared, worker: &WorkerSnapshot) -> bool {
    let key = (worker.session_id.clone(), worker.worker_epoch.clone());
    let seen = shared.highwaters.lock().get(&key);
    let seen = seen.unwrap_or_else(|| shared.hub.durable_output(&key.0, &key.1));
    worker.last_runtime_seq > seen
}

/// Nothing else ends the wait of a worker that never repeats its last event.
pub(super) fn judge_in_time(shared: &Shared, session: &str) {
    if !shared.hub.awaits_repeats(session) {
        return;
    }
    let (hub, session) = (shared.hub.clone(), session.to_owned());
    tokio::spawn(async move {
        tokio::time::sleep(crate::core::REPEAT_LIMIT).await;
        hub.end_late_repeats(&session);
    });
}
