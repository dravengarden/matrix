//! A Clear of a session that belongs to an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`). The actor holds its queue under the ID of the
//! operation; the Hub says when the transcript is empty.
use super::*;

impl Hub {
    /// The actor holds its queue for this Clear.
    pub fn actor_clears(&self, session_id: &str, operation: String) {
        let mut actors = self.inner.actor_sessions.lock();
        actors.clears.insert(session_id.to_owned(), operation);
    }

    /// The Clear is over, however it ended. Said again, it says nothing.
    pub fn end_actor_clear(&self, session_id: &str) {
        let operation = self.inner.actor_sessions.lock().clears.remove(session_id);
        if let Some(operation) = operation {
            self.give_up_actor_clear(session_id, operation);
        }
    }

    /// End the hold also when nobody knows whether the actor has it. Nothing
    /// else tells the actor that a Clear is over.
    pub fn give_up_actor_clear(&self, session_id: &str, operation: String) {
        self.tell_actor(session_id, Command::ClearOver { operation });
    }

    /// End the Clears of an earlier process. One that the main Store committed
    /// is finished first ([`Hub::restore_clear`]), so that comes before this.
    pub fn settle_actor_clears(&self) {
        let open: Vec<_> = {
            let actors = self.inner.actor_sessions.lock();
            let begun = |(session, view): (&String, &Option<ActorView>)| {
                let operation = view.as_ref()?.clear.clone()?;
                let own = actors.clears.contains_key(session);
                (!own).then(|| (session.clone(), operation))
            };
            actors.views.iter().filter_map(begun).collect()
        };
        for (session, operation) in open {
            self.actor_clears(&session, operation);
            if !self.clear_pending(&session) {
                self.end_actor_clear(&session);
            }
        }
    }
}
