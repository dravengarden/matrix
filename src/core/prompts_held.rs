//! What a session shows of automatic prompts that its actor holds back.
use super::Hub;

impl Hub {
    /// See [`SessionMeta::prompts_held_since_ms`](super::SessionMeta). Every client hears
    /// of a change.
    pub fn show_prompts_held(&self, session_id: &str, since_ms: Option<i64>) {
        let changed = {
            let mut sessions = self.inner.sessions.lock();
            let shown = sessions.get_mut(session_id);
            let shown = shown.map(|session| &mut session.meta.prompts_held_since_ms);
            shown.is_some_and(|shown| std::mem::replace(shown, since_ms) != since_ms)
        };
        if changed {
            self.broadcast_session(session_id);
        }
    }
}
