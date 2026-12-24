//! Sessions whose queue belongs to an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`). The Hub still sees their worker, so it tells the
//! actor what happened to it, in the order in which the Hub decided it. For the
//! Hub's own readers it keeps a copy of what the actor last committed.
use tokio::sync::mpsc;

use super::*;
use crate::matrix_session_rules::session::{Command, Context, Origin};

#[path = "hub_actor_rows.rs"]
mod rows;
pub(in crate::core) use rows::ShownRows;
pub use rows::{ACTOR_REFUSAL, ActorRow, ActorRows};

/// What the Hub knows of an actor's session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActorView {
    /// The message ID of each prompt that waits, if it has one.
    pub queue: Vec<Option<String>>,
    /// The same of its drafts.
    pub drafts: Vec<Option<String>>,
    /// When its scheduled drafts are due.
    pub schedules: Vec<i64>,
    pub paused: bool,
    /// A prompt left the queue, and no worker is known to have it.
    pub leaving: bool,
    /// The message ID of that prompt.
    pub sent: Option<String>,
    /// The message that ends the running turn and takes the next one.
    pub delivery_hold: Option<String>,
}

/// What stands before a new prompt of a session, whoever has its queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Waiting {
    pub paused: bool,
    pub queued: usize,
    /// A prompt is on its way to the worker.
    pub leaving: bool,
    /// The same, or a turn runs.
    pub in_flight: bool,
}

/// Something that the actor of this session must hear.
pub type ActorReport = (String, Command);

#[derive(Default)]
pub(super) struct ActorSessions {
    /// None while nobody could read the actor's state yet.
    views: HashMap<String, Option<ActorView>>,
    rows: HashMap<String, ActorRows>,
    /// See [`Hub::keep_rows_beside_actor`].
    #[cfg(test)]
    beside: bool,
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
        let row = |view: &Option<ActorView>| {
            let view = view.as_ref()?;
            Some((view.paused, view.schedules.iter().min().copied()))
        };
        let now = row(&view);
        let before = {
            let views = &mut self.inner.actor_sessions.lock().views;
            views.insert(session_id.to_owned(), view)
        };
        if before.is_none_or(|before| row(&before) != now) {
            self.broadcast_session(session_id);
        }
    }

    /// The state of an actor as it was read, unless it has shown a newer one.
    pub fn show_read_actor(&self, session_id: &str, view: ActorView) {
        {
            let views = &mut self.inner.actor_sessions.lock().views;
            let known = views.entry(session_id.to_owned()).or_default();
            if known.is_some() {
                return;
            }
            *known = Some(view);
        }
        self.broadcast_session(session_id);
    }

    #[must_use]
    pub fn actor_view(&self, session_id: &str) -> Option<ActorView> {
        (self.inner.actor_sessions.lock().views.get(session_id)).cloned()?
    }

    /// Every reader who wants to know whether a session is idle or paused asks
    /// here: the Hub's own queue of an actor's session is empty. A session
    /// whose actor nobody has read yet counts as paused and busy.
    pub(super) fn waiting(&self, s: &Session) -> Waiting {
        let actors = self.inner.actor_sessions.lock();
        match actors.views.get(&s.meta.id) {
            None => Waiting {
                paused: s.meta.paused,
                queued: s.queue.len(),
                leaving: s.dispatch_pending.is_some(),
                in_flight: s.in_flight,
            },
            Some(None) => Waiting {
                paused: true,
                queued: 1,
                leaving: true,
                in_flight: true,
            },
            Some(Some(view)) => Waiting {
                paused: view.paused,
                queued: view.queue.len(),
                leaving: s.dispatch_pending.is_some() || view.leaving,
                in_flight: s.in_flight || view.leaving,
            },
        }
    }

    /// Whether a prompt with this message ID waits in the session's queue. One
    /// may, as long as nobody has read its actor.
    pub(super) fn has_in_queue(&self, s: &Session, wanted: impl Fn(&str) -> bool) -> bool {
        let actors = self.inner.actor_sessions.lock();
        match actors.views.get(&s.meta.id) {
            None => (s.queue.iter()).any(|row| row.cmid.as_deref().is_some_and(&wanted)),
            Some(None) => true,
            Some(Some(view)) => {
                (view.queue.iter()).any(|cmid| cmid.as_deref().is_some_and(&wanted))
            }
        }
    }

    /// Whether an actor is known to have this prompt in its queue.
    pub(super) fn actor_queues(&self, s: &Session, cmid: &str) -> bool {
        let view = self.actor_view(&s.meta.id);
        view.is_some_and(|view| view.queue.iter().flatten().any(|queued| queued == cmid))
    }

    /// Whether an actor keeps this prompt as a draft.
    pub(super) fn actor_parks(&self, s: &Session, cmid: &str) -> bool {
        let view = self.actor_view(&s.meta.id);
        view.is_some_and(|view| view.drafts.iter().flatten().any(|draft| draft == cmid))
    }

    /// Whether an actor sends this very prompt, and no worker is known to have
    /// it.
    pub(super) fn actor_sends(&self, s: &Session, cmid: &str) -> bool {
        let view = self.actor_view(&s.meta.id);
        view.is_some_and(|view| view.leaving && view.sent.as_deref() == Some(cmid))
    }

    /// When the scheduled drafts of the session are due.
    pub(super) fn schedules(&self, s: &Session) -> Vec<i64> {
        if self.is_actor_session(&s.meta.id) {
            let view = self.actor_view(&s.meta.id);
            return view.map_or_else(Vec::new, |view| view.schedules);
        }
        let due = |draft: &QueuedMessage| draft.schedule.as_ref().map(|at| at.fire_at_ms);
        s.drafts.iter().filter_map(due).collect()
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

#[cfg(test)]
#[path = "hub_actor_sessions_tests.rs"]
mod tests;
