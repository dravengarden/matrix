//! Turns that no worker of the connected Machine has.
use std::sync::atomic::Ordering;

use super::{CoreCommand, RemoteRuntime, Shared};
use crate::core::Status;
use crate::runtime_wire::WorkerState;

impl RemoteRuntime {
    /// Whether the Machine has reported all its workers, none of them is for this
    /// session, and none is about to be.
    #[must_use]
    pub fn worker_absent(&self, session_id: &str) -> bool {
        let shared = &self.shared;
        let ended = |state| matches!(state, WorkerState::Exited | WorkerState::Crashed);
        let reported = (shared.workers.lock().get(session_id)).map(|worker| worker.state);
        self.inventory_settled()
            && reported.is_none_or(ended)
            && !self.has_pending_prompt(session_id)
            && !shared.optimistic_revivals.lock().contains(session_id)
            && !shared.active_reset_owners.lock().contains_key(session_id)
    }

    /// Stop the turn. Without a worker it ends here at once, and the Machine is
    /// not told: it would keep the stop for the next worker.
    pub fn stop_turn(&self, session_id: &str) {
        let hub = &self.shared.hub;
        let absent = || self.worker_absent(session_id);
        let over =
            hub.end_absent_turn(session_id, None, absent) || hub.stopped_without_worker(session_id);
        if !(over && absent()) {
            self.cancel(session_id);
        }
    }
}

/// The status that a worker reports. If it still has a turn that was stopped
/// without it, it hears of the stop now.
pub(super) fn project_reported(
    shared: &Shared,
    session_id: &str,
    status: Status,
    detail: Option<String>,
) {
    let stopped = status == Status::Busy && shared.hub.stopped_without_worker(session_id);
    super::snapshot::project_status(shared, session_id, status, detail);
    if !stopped {
        return;
    }
    let value = shared.command_counter.fetch_add(1, Ordering::Relaxed);
    let command_id = format!("cancel-{}-{value}", std::process::id());
    let command = CoreCommand::Cancel {
        session_id: session_id.to_owned(),
        command_id: command_id.clone(),
    };
    super::insert_pending(shared, command_id, command);
    let _ = shared.notify.send(());
}
