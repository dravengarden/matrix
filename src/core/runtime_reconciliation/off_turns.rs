//! The turn that was running when its account was switched off. What it still
//! reports is recorded until it ends or its worker is gone. Then the session is
//! interrupted for that reason, and its queue waits for a person.
use super::{ABSENT_WORKER_DETAIL, Hub, Status};

pub const ACCOUNT_OFF_DETAIL: &str =
    "the account of this session is switched off; what waits in its queue stays there";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffTurn {
    pub worker_epoch: String,
    /// None: only that its worker is gone is known.
    pub turn_id: Option<String>,
}

impl Hub {
    /// Whether a turn of this session has not ended. `back`: also one that was given
    /// up after a restart or without a worker, for a worker that still has it.
    #[must_use]
    pub fn has_open_turn(&self, id: &str, back: bool) -> bool {
        self.status(id) == Some(Status::Busy)
            || self.holds_slot(id)
            || self.session_runtime_reconciliation_pending(id)
            || back
                && (self.is_reported_cut_off(id)
                    || self.is_interrupted_by(id, ABSENT_WORKER_DETAIL))
    }

    #[must_use]
    pub fn active_turn(&self, id: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        sessions.get(id)?.active_turn_id.clone()
    }

    #[must_use]
    pub fn off_turn(&self, id: &str) -> Option<OffTurn> {
        self.inner
            .runtime_reconciliation
            .off_turns
            .lock()
            .get(id)
            .cloned()
    }

    pub fn keep_off_turn(&self, id: &str, turn: OffTurn) {
        let mut turns = self.inner.runtime_reconciliation.off_turns.lock();
        turns.insert(id.to_owned(), turn);
    }

    /// The turn is over, or its account is on again.
    pub fn forget_off_turn(&self, id: &str) {
        self.inner
            .runtime_reconciliation
            .off_turns
            .lock()
            .remove(id);
    }

    /// Say why the session goes no further. Called before the slot of the turn is
    /// free, so that nothing follows it.
    pub fn stop_for_account(&self, id: &str) {
        let detail = Some(ACCOUNT_OFF_DETAIL.to_owned());
        self.set_status(id, Status::Interrupted, detail);
    }

    /// Whether `status`, which a worker without a turn reports, says less than what
    /// the session already shows.
    pub(in crate::core) fn stays_off(&self, id: &str, status: Status) -> bool {
        matches!(status, Status::Running | Status::Exited)
            && self.is_interrupted_by(id, ACCOUNT_OFF_DETAIL)
    }
}
