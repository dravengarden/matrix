//! Sessions whose queue belongs to an actor (Stage 7 of
//! `chg-n24pzc-hub-sunset`). The Hub still sees their worker, so it tells the
//! actor what happened to it, in the order in which the Hub decided it. For the
//! Hub's own readers it keeps a copy of what the actor last committed.
use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::{
    matrix_session_rules::{
        Status as RuleStatus,
        session::{Command, Context, Origin, Settings, Stage},
    },
    prompt_origin::DeliveryOrigin,
};

#[path = "hub_actor_clears.rs"]
mod clears;
#[path = "hub_actor_rows.rs"]
mod rows;
#[path = "hub_actor_settings.rs"]
mod settings;
#[path = "hub_actor_timers.rs"]
mod timers;
pub(in crate::core) use rows::ShownRows;
pub use rows::{ACTOR_REFUSAL, ActorRow, ActorRows};
#[path = "unavailable_sessions.rs"]
mod unavailable_sessions;
pub use unavailable_sessions::{SessionMark, WorkOwner};

/// What the Hub knows of an actor's session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActorView {
    /// The message ID of each prompt that waits, if it has one.
    pub queue: Vec<Option<String>>,
    /// The same of its drafts.
    pub drafts: Vec<Option<String>>,
    /// When its scheduled drafts are due.
    pub schedules: Vec<i64>,
    /// The message IDs of those, as far as they have one.
    pub scheduled: Vec<String>,
    pub paused: bool,
    /// Only a person may resume it or send past the pause.
    pub needs_person: bool,
    /// A prompt left the queue, and no worker is known to have it.
    pub leaving: bool,
    /// The message ID of that prompt.
    pub sent: Option<String>,
    /// The message that ends the running turn and takes the next one.
    pub delivery_hold: Option<String>,
    /// The prompt whose turn is not over for the actor.
    pub way: Option<ActorWay>,
    /// Its slot is taken, by that prompt or by one that the worker had.
    pub taken: bool,
    pub status: Option<RuleStatus>,
    pub stop_asked: bool,
    pub settings: Settings,
    /// The Clear that holds its queue.
    pub clear: Option<String>,
    /// When the agent wants to be woken.
    pub wakeup: Option<i64>,
    /// What its recovery drafts that nobody has changed had left under.
    pub untouched: Vec<String>,
    /// Those of them that the transcript did not have before the draft was made.
    pub sought: Vec<String>,
}

/// A prompt that an actor sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorWay {
    pub generation: u64,
    pub epoch: u64,
    /// The message IDs under which it may have left.
    pub sought: Vec<String>,
    /// The actor's own name for it, which no other prompt has.
    pub item: String,
    /// Under its own message ID it leaves only as this. When the ID belongs to
    /// a prompt of another origin, it leaves under that of the attempt.
    pub origin: DeliveryOrigin,
    pub stage: Stage,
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
    /// A message is about to end the running turn and takes the next one.
    pub delivery_held: bool,
}

/// Something that the actor of this session must hear.
pub struct ActorReport {
    pub session: String,
    pub rule: Command,
    /// Only for this generation, when the report names a prompt of it that may
    /// be older than this process.
    pub generation: Option<u64>,
    /// Nothing leaves with it.
    pub quiet: bool,
    pub late: Option<Box<Late>>,
    /// Hears when nothing is left to do for this report.
    pub stored: Option<oneshot::Sender<()>>,
}

/// What to do instead when the actor has forgotten the prompt.
pub struct Late {
    pub rule: Command,
    pub text: String,
    pub content: Vec<serde_json::Value>,
}

#[derive(Default)]
pub(super) struct ActorSessions {
    /// None while nobody could read the actor's state yet.
    pub(super) views: HashMap<String, Option<ActorView>>,
    rows: HashMap<String, ActorRows>,
    /// See [`Hub::keep_rows_beside_actor`].
    #[cfg(test)]
    beside: bool,
    reports: Option<mpsc::UnboundedSender<ActorReport>>,
    /// The Clears of this process that are not over.
    clears: HashMap<String, String>,
    /// When a timer last fired, by provider and account.
    timers: HashMap<(String, String), i64>,
    /// The Hub's number of what holds a session's slot, and the actor's number
    /// of the same prompt. None: the worker had it before this process.
    pub(super) slots: HashMap<String, (u64, Option<u64>)>,
    /// Generation and epoch of the last prompt whose echo the actor heard of.
    pub(super) told_shown: HashMap<String, (u64, u64)>,
    /// The last prompt that each actor sent through this process.
    pub(super) last: HashMap<String, hub_actor_evidence::Attempt>,
    /// Returned prompts that their actors have not stored yet, by session and
    /// command.
    pub(super) returns: HashMap<(String, String), oneshot::Receiver<()>>,
    moved: unavailable_sessions::Marks,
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
        let (before, renamed) = {
            let mut sessions = self.inner.sessions.lock();
            // Its actor may still finish a turn when the session is gone.
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let views = &mut self.inner.actor_sessions.lock().views;
            let shown = view.as_ref().map(|view| view.settings.clone());
            let before = views.insert(session_id.to_owned(), view);
            let known = before.iter().flatten().next().map(|view| &view.settings);
            let renamed = shown.is_some_and(|now| settings::project(s, known, &now));
            (before, renamed)
        };
        if renamed || before.is_none_or(|before| row(&before) != now) {
            self.broadcast_session(session_id);
        }
    }

    /// The state of an actor as it was read, unless it has shown a newer one.
    pub fn show_read_actor(&self, session_id: &str, view: ActorView) {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let views = &mut self.inner.actor_sessions.lock().views;
            let known = views.entry(session_id.to_owned()).or_default();
            if known.is_some() {
                return;
            }
            settings::project(s, None, &view.settings);
            *known = Some(view);
        }
        self.broadcast_session(session_id);
    }

    /// The session is gone for good. Call it with the session lock held.
    pub(super) fn forget_actor(&self, session_id: &str) {
        let mut actors = self.inner.actor_sessions.lock();
        actors.views.remove(session_id);
        actors.rows.remove(session_id);
        actors.slots.remove(session_id);
        actors.told_shown.remove(session_id);
        actors.last.remove(session_id);
        actors.clears.remove(session_id);
        actors
            .returns
            .retain(|(session, _), _| session != session_id);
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
                delivery_held: s.delivery_hold.is_some(),
            },
            Some(None) => Waiting {
                paused: true,
                queued: 1,
                leaving: true,
                in_flight: true,
                delivery_held: true,
            },
            Some(Some(view)) => Waiting {
                paused: view.paused,
                queued: view.queue.len(),
                leaving: s.dispatch_pending.is_some() || view.leaving,
                in_flight: s.in_flight || view.leaving,
                delivery_held: view.delivery_hold.is_some(),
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

    /// Whether an actor keeps this prompt as a draft that no timer sends.
    pub(super) fn actor_drafts(&self, s: &Session, cmid: &str) -> bool {
        let timed = |view: &ActorView| view.scheduled.iter().any(|draft| draft == cmid);
        self.actor_parks(s, cmid) && !self.actor_view(&s.meta.id).is_some_and(|view| timed(&view))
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
        self.report_to_actor(ActorReport {
            session: session_id.to_owned(),
            rule: report,
            generation: None,
            quiet: false,
            late: None,
            stored: None,
        });
    }

    /// The same for any report. Without a listener, as while the Controller
    /// stops, it is dropped, and with it [`ActorReport::stored`].
    pub(super) fn report_to_actor(&self, report: ActorReport) {
        let actors = self.inner.actor_sessions.lock();
        if actors.views.contains_key(&report.session)
            && let Some(reports) = &actors.reports
        {
            let _ = reports.send(report);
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
            match self.handoff_successor(session_id) {
                Some(_) => Context::TakenOver,
                None => Context::Open,
            }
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
