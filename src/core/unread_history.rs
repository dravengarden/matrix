//! Sessions whose stored history cannot be read: those that moved to the ledger
//! while it, or their part of it, is damaged or gone. Nothing can stand in for
//! it, so such a session stays cold. It takes no output, starts no worker and
//! sends nothing, and keeps its queue and drafts.
//!
//! Any later read may bring the history back. The hold on its prompts ends only
//! in [`Hub::release_history`], so that sessions which come back together do
//! not all send at once.
use super::{Hub, Session, startup_failure};
use crate::store::RestoreHistory;

/// What the owner sees.
pub const HISTORY_UNAVAILABLE: &str = "The history of this session cannot be read right now. \
     Nothing is sent until it can be read again; the queue and drafts are kept.";

impl Session {
    pub(super) fn history_reason(&self) -> Option<String> {
        self.unavailable().map(str::to_owned)
    }

    fn unavailable(&self) -> Option<&'static str> {
        self.history_unavailable
            .then(|| self.output_pause.unwrap_or(HISTORY_UNAVAILABLE))
    }

    /// What the start could not learn from the history.
    pub(super) fn learn_history(&mut self, history: &RestoreHistory, checkpoint: Option<u64>) {
        self.event_count = history.event_count;
        self.next_seq = self.next_seq.max(history.next_seq);
        self.restored_context_has_user_message = Some(history.context_has_user_message());
        self.startup_history_only = history.startup_history_only(self.meta.status, checkpoint)
            && !startup_failure::turn_status(self.meta.status);
        self.restored_last_event_at_ms = history.last_event_at_ms;
        self.last_activity =
            super::restored_last_activity(history.last_event_at_ms, super::now_ms());
    }
}

impl Hub {
    /// Why the session does nothing now, if its history is the reason.
    #[must_use]
    pub fn history_unavailable(&self, id: &str) -> Option<&'static str> {
        let sessions = self.inner.sessions.lock();
        sessions.get(id)?.unavailable()
    }

    /// The history could not be read, and is not here either.
    pub(super) fn hold_for_history(&self, id: &str) {
        let held = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions.get_mut(id).filter(|s| s.cold_tail.is_some());
            session.is_some_and(|s| !std::mem::replace(&mut s.history_unavailable, true))
        };
        if held {
            tracing::error!(session = %id, "session history unavailable; the session is held");
            self.broadcast_session(id);
        }
    }

    /// The sessions held for their history or a pause that is over, in the order
    /// of the session list.
    #[must_use]
    pub fn sessions_held_for_history(&self) -> Vec<String> {
        let sessions = self.inner.sessions.lock();
        let order = self.inner.order.lock();
        let held = |id: &&String| {
            let session = sessions.get(*id);
            session.is_some_and(|session| session.history_unavailable)
                && !self.output_is_held(id)
                && !self.output_is_paused(id)
        };
        order.iter().filter(held).cloned().collect()
    }

    /// End the hold of a session whose history is here again. Its queue goes on
    /// under the usual rules. Tells whether it had prompts waiting, `None` while
    /// the session is still held.
    pub fn release_history(&self, id: &str) -> Option<bool> {
        if self.output_is_held(id) || self.output_is_paused(id) {
            return None;
        }
        let waiting = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions.get_mut(id).filter(|s| s.cold_tail.is_none())?;
            session.history_unavailable = false;
            session.output_pause = None;
            self.waiting(session).queued > 0
        };
        tracing::info!(session = %id, "session history is available again");
        self.broadcast_session(id);
        self.settle_restored_cancels(id);
        self.try_drain(id);
        Some(waiting)
    }
}

#[cfg(test)]
#[path = "unread_history_tests.rs"]
mod tests;
