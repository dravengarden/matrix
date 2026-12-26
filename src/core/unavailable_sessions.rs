//! Sessions that the start left out, because their rows in the main Store are
//! old, or may be. The Hub has no session for them, so nothing here can send a
//! prompt, start a worker or store a row for one. People still see them, with
//! the reason.
use super::{ActorSessions, Hub, SessionMeta};

/// What the main Store says about a session that leaves it. A session without a
/// mark belongs to the Hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMark {
    /// Only the ledger can tell who has the session.
    Moving,
    /// Its actor has it.
    Moved,
    /// Nobody may act for it, for this reason.
    Unavailable(String),
}

/// Who queues the notices of a session, and answers for its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkOwner {
    Hub,
    Actor,
    /// It is on its way, or somebody has to look at it first. What is for it waits.
    Nobody,
}

struct LeftOut {
    /// What a list shows. None if the main Store has no such session.
    meta: Option<SessionMeta>,
    reason: String,
}

#[derive(Default)]
pub(super) struct Marks {
    marks: super::HashMap<String, SessionMark>,
    /// Sorted, so that every list has them in the same order.
    left_out: std::collections::BTreeMap<String, LeftOut>,
    /// No session may act, for this reason, also one that is made later.
    every: Option<String>,
}

impl ActorSessions {
    fn left_out(&self, session_id: &str) -> Option<&LeftOut> {
        self.moved.left_out.get(session_id)
    }

    fn refusal(&self, session_id: &str) -> Option<&String> {
        let own = self.left_out(session_id).map(|left_out| &left_out.reason);
        self.moved.every.as_ref().or(own)
    }
}

impl Hub {
    /// The main Store has this mark now.
    pub fn mark_session(&self, session_id: &str, mark: SessionMark) {
        let marks = &mut self.inner.actor_sessions.lock().moved.marks;
        marks.insert(session_id.to_owned(), mark);
    }

    /// The main Store has no mark any more: the Hub has the session again.
    pub fn unmark_session(&self, session_id: &str) {
        let marks = &mut self.inner.actor_sessions.lock().moved.marks;
        marks.remove(session_id);
    }

    /// An actor asks this before it takes a command. Until the main Store says
    /// that the session has moved, a restart may give it back to the Hub.
    ///
    /// # Errors
    /// Why the actor may not act.
    pub fn actor_may_act(&self, session_id: &str) -> Result<(), String> {
        let moved = &self.inner.actor_sessions.lock().moved;
        if let Some(reason) = &moved.every {
            return Err(reason.clone());
        }
        match moved.marks.get(session_id) {
            Some(SessionMark::Moved) => Ok(()),
            Some(SessionMark::Moving) => Err("the move of this session is not finished".to_owned()),
            Some(SessionMark::Unavailable(reason)) => Err(reason.clone()),
            None => Err("the main Store has no mark that this session moved".to_owned()),
        }
    }

    /// Also the Hub for a session that nobody knows.
    #[must_use]
    pub fn work_owner(&self, session_id: &str) -> WorkOwner {
        let actors = self.inner.actor_sessions.lock();
        if actors.moved.every.is_some() {
            return WorkOwner::Nobody;
        }
        let has = actors.views.contains_key(session_id);
        match actors.moved.marks.get(session_id) {
            None if !has => WorkOwner::Hub,
            Some(SessionMark::Moved) if has && actors.left_out(session_id).is_none() => {
                WorkOwner::Actor
            }
            _ => WorkOwner::Nobody,
        }
    }

    /// The start does not restore this session. `meta` is only for display.
    pub fn leave_out(&self, session_id: &str, meta: Option<SessionMeta>, mark: SessionMark) {
        let reason = match &mark {
            SessionMark::Unavailable(reason) => reason.clone(),
            SessionMark::Moving | SessionMark::Moved => {
                "this session has moved to an actor that is not running".to_owned()
            }
        };
        let moved = &mut self.inner.actor_sessions.lock().moved;
        moved.marks.insert(session_id.to_owned(), mark);
        moved
            .left_out
            .insert(session_id.to_owned(), LeftOut { meta, reason });
    }

    /// The start restores this session, but not its queue. Until its actor is
    /// there and [`Self::admit_left_out`] is called, it is shown as unavailable,
    /// and takes neither a command nor an event.
    pub fn await_actor(&self, session_id: &str) {
        self.leave_out(session_id, None, SessionMark::Moved);
        let views = &mut self.inner.actor_sessions.lock().views;
        views.entry(session_id.to_owned()).or_default();
    }

    /// This session is about to be registered, and only its actor will have it.
    /// Until [`Self::admit_left_out`] it takes nothing, for this reason.
    pub fn await_birth(&self, session_id: &str, reason: &str) {
        let reason = SessionMark::Unavailable(reason.to_owned());
        self.leave_out(session_id, None, reason);
        let views = &mut self.inner.actor_sessions.lock().views;
        views.entry(session_id.to_owned()).or_default();
    }

    /// It was not registered after all, or nobody can read its row.
    pub fn forget_birth(&self, session_id: &str) {
        let mut actors = self.inner.actor_sessions.lock();
        actors.views.remove(session_id);
        actors.moved.marks.remove(session_id);
        actors.moved.left_out.remove(session_id);
    }

    /// Any session may have an actor in a ledger that nobody can read. Until the
    /// next start all of them are only shown, like one whose actor is not there.
    pub fn hold_every_session(&self, reason: String) {
        self.inner.actor_sessions.lock().moved.every = Some(reason);
    }

    /// The start restores this session while every one is held. Its queue stays
    /// in the main Store, as it is.
    pub fn show_held(&self, session_id: &str) {
        let views = &mut self.inner.actor_sessions.lock().views;
        views.entry(session_id.to_owned()).or_default();
    }

    /// Why no session may act, whichever it is.
    #[must_use]
    pub fn every_session_held(&self) -> Option<String> {
        self.inner.actor_sessions.lock().moved.every.clone()
    }

    /// The sessions that wait for their actors, and whether each can be shown.
    #[must_use]
    pub fn awaited_actors(&self) -> Vec<(String, bool)> {
        let actors = self.inner.actor_sessions.lock();
        if actors.moved.every.is_some() {
            return Vec::new();
        }
        let waiting = |(id, view): (&String, &Option<super::ActorView>)| {
            let there = view.is_some() && actors.rows.contains_key(id);
            actors.left_out(id).map(|_| (id.clone(), there))
        };
        actors.views.iter().filter_map(waiting).collect()
    }

    /// The Hub has nothing of this session, because the start left it out.
    #[must_use]
    pub fn is_absent(&self, session_id: &str) -> bool {
        self.is_left_out(session_id) && !self.is_actor_session(session_id)
    }

    /// Someone who has read the ledger restores these sessions after all. Clients get
    /// one new list for all of them: one for each takes longer than the whole start.
    pub fn admit_left_out<'a>(&self, sessions: impl IntoIterator<Item = &'a str>) {
        let mut removed = false;
        {
            let left_out = &mut self.inner.actor_sessions.lock().moved.left_out;
            for session in sessions {
                removed |= left_out.remove(session).is_some();
            }
        }
        if removed {
            self.broadcast_sessions();
        }
    }

    #[must_use]
    pub fn is_left_out(&self, session_id: &str) -> bool {
        let actors = self.inner.actor_sessions.lock();
        actors.refusal(session_id).is_some()
    }

    /// The sessions that a loop may look after by itself. One that was left out
    /// stays as it is: whatever is tried for it is refused, on every round.
    #[must_use]
    pub fn sessions_to_look_after(&self) -> Vec<SessionMeta> {
        let mut sessions = self.session_list();
        sessions.retain(|session| !self.is_left_out(&session.id));
        sessions
    }

    /// Nobody has this session any more: it is not only left out.
    #[must_use]
    pub fn session_is_gone(&self, session_id: &str) -> bool {
        self.session_info(session_id).is_none() && !self.is_left_out(session_id)
    }

    /// The reason, if the start left this session out.
    #[must_use]
    pub fn left_out_reason(&self, session_id: &str) -> Option<String> {
        let actors = self.inner.actor_sessions.lock();
        actors.refusal(session_id).cloned()
    }

    /// The row that a list shows for a session that the start left out.
    #[must_use]
    pub fn left_out_row(&self, session_id: &str) -> Option<SessionMeta> {
        let actors = self.inner.actor_sessions.lock();
        actors.left_out(session_id)?.row()
    }

    pub(in crate::core) fn left_out_rows(&self) -> Vec<SessionMeta> {
        let actors = self.inner.actor_sessions.lock();
        let rows = actors.moved.left_out.values();
        rows.filter_map(LeftOut::row).collect()
    }
}

impl LeftOut {
    fn row(&self) -> Option<SessionMeta> {
        let mut meta = self.meta.clone()?;
        meta.history_unavailable = Some(self.reason.clone());
        Some(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_actor_acts_only_when_the_main_store_says_moved() {
        let hub = Hub::new();
        assert!(hub.actor_may_act("s").is_err());
        hub.mark_session("s", SessionMark::Moving);
        assert!(hub.actor_may_act("s").is_err());
        hub.mark_session("s", SessionMark::Unavailable("held".to_owned()));
        assert_eq!(hub.actor_may_act("s"), Err("held".to_owned()));
        hub.mark_session("s", SessionMark::Moved);
        assert_eq!(hub.actor_may_act("s"), Ok(()));
        hub.unmark_session("s");
        assert!(hub.actor_may_act("s").is_err());
    }

    #[test]
    fn no_loop_looks_after_a_session_that_was_left_out() {
        let hub = Hub::new();
        for id in ["s", "waits-for-its-actor"] {
            assert!(hub.project_persisted_session(crate::store::fixtures::session(id)));
        }
        let ids = || {
            let sessions = hub.sessions_to_look_after().into_iter();
            sessions.map(|session| session.id).collect::<Vec<_>>()
        };
        assert_eq!(ids().len(), 2);
        hub.await_actor("waits-for-its-actor");
        assert_eq!(hub.session_list().len(), 2);
        assert_eq!(ids(), ["s"]);
        hub.admit_left_out(["waits-for-its-actor"]);
        assert_eq!(ids().len(), 2);
        hub.hold_every_session("no ledger".to_owned());
        assert!(ids().is_empty());
        assert_eq!(hub.session_list().len(), 2);
    }

    #[test]
    fn a_session_that_was_left_out_is_shown_and_not_there() {
        let hub = Hub::new();
        let meta = crate::store::fixtures::session("s");
        let mark = SessionMark::Unavailable("no ledger".to_owned());
        hub.leave_out("s", Some(meta), mark);
        hub.leave_out("gone", None, SessionMark::Moved);
        let shown = hub.session_list_for_client(|_| true);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].history_unavailable.as_deref(), Some("no ledger"));
        assert!(hub.session_list().is_empty());
        assert!(hub.session_info("s").is_none());
        assert!(hub.is_left_out("s") && hub.is_left_out("gone"));
        assert!(hub.actor_may_act("s").is_err());
        assert!(hub.actor_may_act("gone").is_ok());
        hub.admit_left_out(["s"]);
        assert!(hub.session_list_for_client(|_| true).is_empty());
    }

    #[test]
    fn a_start_that_restores_many_sessions_shows_one_list() {
        let hub = Hub::new();
        for session in ["a", "b", "c"] {
            hub.leave_out(session, None, SessionMark::Moved);
        }
        let mut heard = hub.subscribe();
        hub.admit_left_out(["a", "b", "never left out"]);
        assert!(!hub.is_left_out("a") && !hub.is_left_out("b") && hub.is_left_out("c"));
        assert_eq!(std::iter::from_fn(|| heard.try_recv().ok()).count(), 1);
        hub.admit_left_out(["a"]);
        assert!(heard.try_recv().is_err(), "nothing changed");
    }
}
