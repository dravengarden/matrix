//! A Machine that connects reports its idle workers first, and then repeats the
//! events that no Controller acknowledged. The end of a turn can be among them.

use super::{RemoteRuntime, Shared, WorkerSnapshot};
use crate::core::HandoffOwner;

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

impl RemoteRuntime {
    /// Who can still tell about a prompt of this session that left on an earlier connection.
    /// The reason says why nobody can know yet. No time ends that: the Machine has to report
    /// its worker, and everything that the worker reports has to be here. What other
    /// sessions wait for does not count.
    pub fn owner_after_repeats(&self, session: &str) -> Result<HandoffOwner, &'static str> {
        let shared = &self.shared;
        if !self.connected() {
            return Err("the Machine is not connected");
        }
        if shared.hub.misses_output(session) {
            return Err("output of its worker is missing");
        }
        let Some(worker) = self.worker_snapshot(session) else {
            return if self.reports_no_worker(session) {
                Ok(HandoffOwner::Gone)
            } else {
                Err("the Machine has not told which workers it has")
            };
        };
        let unread = shared.pending_inventory.lock().contains_key(session)
            || shared.pending_worker_events.lock().contains_key(session);
        if !shared
            .inventory_seen
            .load(std::sync::atomic::Ordering::Acquire)
        {
            Err("the Machine has not told which workers it has")
        } else if unread || pending(shared, &worker) {
            Err("its worker repeats what it did")
        } else {
            Ok(HandoffOwner::Reported(Box::new(worker)))
        }
    }

    /// Whether this connection has the command itself. Its prompt is recorded here before
    /// anything can see its stored record, and stays until its end is known, or the end of
    /// the worker that had accepted it.
    pub(super) fn carries(&self, session: &str, command: &str) -> bool {
        self.shared.pending.lock().contains_key(command)
            || self.shared.in_flight_prompts.lock().carries(command)
                && !self.shared.hub.is_left(session, command)
    }
}
