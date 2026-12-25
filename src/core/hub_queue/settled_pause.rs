//! The pause of a session whose queue may have prompts that its agent already got.
//! A person settled what the two databases disagreed about, and has to look before
//! anything of it leaves.
use super::*;
use crate::prompt_origin::RequestCaller;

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

    /// A person lets the queue go on, whatever paused it.
    pub fn resume_for_person(&self, session_id: &str) {
        self.pause_or_resume(session_id, false, true);
    }
}
