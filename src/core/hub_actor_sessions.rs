//! Sessions whose queue belongs to an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`). The Hub still sees their worker, so it tells the
//! actor what happened to it, in the order in which the Hub decided it. For the
//! Hub's own readers it keeps a copy of what the actor last committed.
use tokio::sync::mpsc;

use super::*;
use crate::matrix_session_rules::session::{Command, Context, Origin};

/// What the Hub knows of an actor's session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActorView {
    pub queued: usize,
    pub drafts: usize,
    pub paused: bool,
}

/// What stands before a new prompt of a session, whoever has its queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Waiting {
    pub paused: bool,
    pub queued: bool,
}

/// Something that the actor of this session must hear.
pub type ActorReport = (String, Command);

#[derive(Default)]
pub(super) struct ActorSessions {
    /// None while nobody could read the actor's state yet.
    views: HashMap<String, Option<ActorView>>,
    reports: Option<mpsc::UnboundedSender<ActorReport>>,
    /// The Hub's number of what holds a session's slot, and the actor's number
    /// of the same prompt. None: the worker had it before this process.
    slots: HashMap<String, (u64, Option<u64>)>,
}

/// What the Controller sees when an actor decides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorFacts {
    pub open: bool,
    pub unread: bool,
    pub context: Context,
}

impl Hub {
    /// The reports from here on. A new listener replaces the one before.
    pub fn listen_for_actors(&self) -> mpsc::UnboundedReceiver<ActorReport> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.inner.actor_sessions.lock().reports = Some(tx);
        rx
    }

    /// The session belongs to an actor, whose committed state looks like this.
    pub fn show_actor(&self, session_id: &str, view: Option<ActorView>) {
        let mut actors = self.inner.actor_sessions.lock();
        actors.views.insert(session_id.to_owned(), view);
    }

    #[must_use]
    pub fn actor_view(&self, session_id: &str) -> Option<ActorView> {
        (self.inner.actor_sessions.lock().views.get(session_id)).copied()?
    }

    /// A session whose actor cannot be read counts as paused with a full queue,
    /// so that nobody takes it for idle.
    pub(super) fn waiting(&self, s: &Session) -> Waiting {
        let actors = self.inner.actor_sessions.lock();
        match actors.views.get(&s.meta.id) {
            None => Waiting {
                paused: s.meta.paused,
                queued: !s.queue.is_empty(),
            },
            Some(view) => Waiting {
                paused: view.is_none_or(|view| view.paused),
                queued: view.is_none_or(|view| view.queued > 0),
            },
        }
    }

    #[must_use]
    pub fn is_actor_session(&self, session_id: &str) -> bool {
        (self.inner.actor_sessions.lock().views).contains_key(session_id)
    }

    /// Tell the actor of the session, if it has one. Give it what the Hub
    /// decided, while the lock under which it did so is still held.
    pub(super) fn tell_actor(&self, session_id: &str, report: Command) {
        let actors = self.inner.actor_sessions.lock();
        if actors.views.contains_key(session_id)
            && let Some(reports) = &actors.reports
        {
            // Nobody listens any more while the Controller stops.
            let _ = reports.send((session_id.to_owned(), report));
        }
    }

    /// The slot that the Hub gave out as `epoch` is taken by this prompt of the
    /// actor, or by one that the worker already had.
    pub(super) fn actor_takes_slot(&self, session_id: &str, epoch: u64, own: Option<u64>) {
        let mut actors = self.inner.actor_sessions.lock();
        if actors.views.contains_key(session_id) || own.is_some() {
            actors.slots.insert(session_id.to_owned(), (epoch, own));
        }
    }

    /// Forget what held the slot. Whoever took it back tells the actor.
    pub(super) fn actor_leaves_slot(&self, session_id: &str, epoch: u64) -> Option<Option<u64>> {
        let mut actors = self.inner.actor_sessions.lock();
        let held = actors.slots.get(session_id).copied();
        let (_, own) = held.filter(|(held, _)| *held == epoch)?;
        actors.slots.remove(session_id);
        Some(own)
    }

    /// The turn that held this slot is over.
    pub(super) fn tell_actor_over(&self, session_id: &str, epoch: u64) {
        if let Some(epoch) = self.actor_leaves_slot(session_id, epoch) {
            self.tell_actor(session_id, Command::Over { epoch });
        }
    }

    pub(super) fn tell_actor_stop(&self, session_id: &str) {
        // Whoever counts as a person lifted the hold before, by its own report.
        let by = Origin::controller("stop");
        self.tell_actor(session_id, Command::AskStop { by });
    }

    /// A person resumes the queue: an earlier stop is over.
    pub fn end_stop(&self, session_id: &str) {
        self.forget_stop_asked(session_id);
        self.tell_actor(session_id, Command::StopOver);
    }

    /// What the actor cannot see itself, for a decision now.
    #[must_use]
    pub fn actor_facts(&self, session_id: &str) -> ActorFacts {
        let dispatch = self.inner.dispatch_tx.lock().clone();
        let open = dispatch.is_some_and(|dispatch| !dispatch.is_closed());
        let unread = self.inspect_session(session_id, |s| s.history_unavailable);
        let allows = |cmid: Option<&str>| self.context_allows_dispatch(session_id, cmid);
        let context = if allows(None) {
            Context::Open
        } else {
            let own = crate::session_context::read(self, session_id).ok();
            let own = own.and_then(|context| Some(context.injection?.cmid));
            Context::Held {
                except: own.filter(|cmid| allows(Some(cmid))),
            }
        };
        ActorFacts {
            open,
            unread: unread != Some(false),
            context,
        }
    }
}
