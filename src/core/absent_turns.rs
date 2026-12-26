//! A Busy session whose connected Machine has no worker for it. No end of that
//! turn can come, so it is judged here. What waits in the queue stays there until
//! a person sends something: nobody knows how far the turn came.
use super::{Hub, Status, runtime_reconciliation};
use crate::matrix_session_rules::restart::Verdict;

/// Not [`super::RESTART_DETAIL`]: after that one, work goes on by itself.
pub const ABSENT_WORKER_DETAIL: &str =
    "the agent's process was gone when its Machine came back — the turn never finished";

/// A session whose worker should have a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusySession {
    pub id: String,
    pub machine_id: String,
    /// It changes with the status.
    pub revision: u64,
}

impl Hub {
    /// Without those that still wait for their worker after a restart, and those
    /// whose history or actor is not here.
    #[must_use]
    pub fn busy_sessions(&self) -> Vec<BusySession> {
        let mut busy: Vec<_> = (self.inner.sessions.lock().iter())
            .filter(|(_, s)| s.meta.status == Status::Busy && s.cold_tail.is_none())
            .map(|(id, s)| BusySession {
                id: id.clone(),
                machine_id: s.meta.machine_id.clone(),
                revision: s.lifecycle_epoch,
            })
            .collect();
        busy.retain(|session| {
            !self.is_left_out(&session.id)
                && !self.session_runtime_reconciliation_pending(&session.id)
        });
        busy
    }

    /// End the turn of this Busy session if its worker is `absent`, by its history.
    /// `revision`: only while its status has not changed since. Returns whether the
    /// session is Busy no more.
    pub fn end_absent_turn(
        &self,
        id: &str,
        revision: Option<u64>,
        absent: impl Fn() -> bool,
    ) -> bool {
        // A worker that comes from now on finds the turn judged.
        let _judging = self.inner.runtime_reconciliation.judging.lock();
        let (now, last) = {
            let sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get(id) else {
                return false;
            };
            let same = revision.is_none_or(|revision| revision == s.lifecycle_epoch);
            // The Hub still hands a prompt over.
            if s.meta.status != Status::Busy || !same || s.dispatch_pending.is_some() {
                return false;
            }
            let last = runtime_reconciliation::verdict(s, false);
            ((s.meta.status, s.lifecycle_epoch), last)
        };
        if !absent() {
            return false;
        }
        // After a stop nothing goes on, however the turn ended.
        if last == Verdict::Finished && !self.is_stop_asked(id) {
            self.set_status_if_revision(id, Some(now), Status::Exited, None)
        } else {
            self.record_restart_interruption_at(id, now, ABSENT_WORKER_DETAIL)
        }
    }

    /// Whether somebody stopped the turn while no worker had it. A worker that
    /// comes back with the turn has not heard of that.
    #[must_use]
    pub fn stopped_without_worker(&self, id: &str) -> bool {
        self.is_stop_asked(id) && self.is_interrupted_by(id, ABSENT_WORKER_DETAIL)
    }
}
