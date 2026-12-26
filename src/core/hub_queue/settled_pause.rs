//! The pause of a session whose queue may have prompts that its agent already got.
//! A person settled what the two databases disagreed about, and has to look before
//! anything of it leaves.
use super::*;
use crate::prompt_origin::RequestCaller;
use crate::store::session_marks::delivery_hold::is_restore_hold;

/// Shown to whoever is no person and wants to go past it.
pub const PAUSE_NEEDS_A_PERSON: &str = "This queue is paused because its prompts may already have been sent. A person must look at it and resume it in the app. Nothing was changed.";

impl Hub {
    /// Whatever is stored there counts: a later release may know more reasons.
    pub(in crate::core) fn restored_pause_reason(&self, session_id: &str) -> bool {
        let prefix = settings_keys::SESSION_PAUSE_REASON_PREFIX;
        self.setting(&format!("{prefix}{session_id}")).is_some()
    }

    /// Whether `caller` may neither end the pause of this session nor send past it.
    /// Nobody but a person may, while its actor was not read.
    pub fn needs_person(&self, session_id: &str, caller: &RequestCaller) -> bool {
        !caller.is_person() && self.waits_for_person(session_id)
    }

    /// Whether only a person may end the pause of this session.
    pub fn waits_for_person(&self, session_id: &str) -> bool {
        if self.is_actor_session(session_id) {
            let view = self.actor_view(session_id);
            return view.is_none_or(|view| view.needs_person);
        }
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .is_some_and(|s| s.pause_needs_person)
    }

    /// A person has released a session that was held after a restore, and the Store has
    /// it: `before` is the delivery hold that it has now. In one step the queue is paused
    /// until a person resumes it, and a request to send at once that had to wait is over.
    /// So nothing leaves.
    pub fn end_restore_hold(&self, session_id: &str, before: Option<String>) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let prefix = settings_keys::SESSION_DELIVERY_HOLD_PREFIX;
            let key = format!("{prefix}{session_id}");
            self.load_settings(vec![(key, serde_json::json!(before))]);
            s.delivery_hold = before;
            (s.meta.paused, s.pause_needs_person) = (true, true);
            s.end_explicit_intent();
            self.settle_explicit_locked(session_id, s);
            self.save_pending_locked(
                session_id,
                s,
                crate::core::hub_managed_calls::PendingSave::default(),
            );
        }
        self.broadcast_session(session_id);
    }

    /// Whether the session is held after a restore, see [`Self::end_restore_hold`].
    pub fn held_after_restore(&self, session_id: &str) -> bool {
        let hold = self.delivery_hold(session_id);
        hold.is_some_and(|hold| is_restore_hold(&hold))
    }

    /// A person lets the queue go on, whatever paused it.
    pub fn resume_for_person(&self, session_id: &str) {
        self.pause_or_resume(session_id, false, true);
    }
}

impl Session {
    /// Whether the queue stays as it is. The release of a restored session leaves it
    /// paused, so nobody resumes it before.
    pub(in crate::core) fn keeps_pause(&self, paused: bool, by_person: bool) -> bool {
        let restored = self.delivery_hold.as_deref().is_some_and(is_restore_hold);
        (self.pause_needs_person && !by_person) || (!paused && restored)
    }
}
