//! The actor `notices:<session>` (Stage 9 of `chg-n24pzc-hub-sunset`). It keeps
//! what is to be told to one session, how far each notice came, and the watches
//! of that session (`watches.rs`). Nothing outside tests adds it to a Home yet.
//!
//! It proposes no effect, so it cannot prompt. A notice goes to the session as
//! one message, and only the session decides whether and when its agent gets it.
//! The message is repeated in one case only: the session has said that it did
//! not take it.
use crate::matrix_session_rules::work::{
    Answer, Command as ToSession, NoticeSource, NoticeState, Refusal, Work, WorkKind,
};
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::{
    call_actor::{self, approvals},
    managed_calls::moved_session::{Settled, settled, told},
    task_actor, workflow_actor,
};
use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, Delivered, RustActor};
use crate::agent_model::NoticeKind;
use crate::store::NoticeDeliveryState as State;
use crate::store::notices::{
    handoffs,
    ledger::{self as rows, Entry, Kept, Left, Moving, NoticeTables},
    rules::{Answers, Notice, Question, Step, project},
    start::{Followed, Page, Verdict},
    watches::{self as watch_rows, Watch, WatchTables},
};

pub const PREFIX: &str = "notices:";
const SESSION: &str = "session:";
/// The library decides about a session it holds after 10 s at most.
const HELD_MS: i64 = 2_000;
const REFUSED_MS: i64 = 60_000;
/// Between two questions about one notice.
const LONGEST_WAIT_MS: i64 = 300_000;

/// Why a notice is taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Because {
    /// The caller has read the result.
    Read,
    OutOfDate,
    /// The caller has stopped the work.
    Stopped,
    /// The conversation that started the work was cleared.
    Cleared,
}

impl Because {
    const fn end(self) -> (State, &'static str) {
        match self {
            Self::Read => (State::Consumed, "result_read"),
            Self::OutOfDate => (State::Unknown, "withdrawn"),
            Self::Stopped => (State::Consumed, "stopped_by_caller"),
            Self::Cleared => (State::Consumed, "session_cleared"),
        }
    }

    const fn knows(self) -> bool {
        matches!(self, Self::Read | Self::Stopped)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Tell the session. Repeating it changes nothing.
    Tell {
        notice: String,
        subject: String,
        text: String,
        source: NoticeSource,
        clear_generation: u64,
        /// The session's lease for the work ends with it.
        ends: Option<Work>,
    },
    /// Take a notice back if the session has not sent it. One that does not
    /// exist yet is remembered, and a later `Tell` tells nothing.
    Untell {
        notice: String,
        subject: String,
        because: Because,
    },
    /// The rows of the transcript from `from` up to `next`.
    Follow {
        from: u64,
        next: u64,
        steps: Vec<Step>,
        known: Vec<(Question, bool)>,
        /// Their turn was over before these rows were read, and there is no row
        /// behind them.
        over: Vec<String>,
    },
    /// What the recovery of a start has decided about a notice that the last
    /// Controller left open. Only as long as it is as it was `seen`.
    Decide {
        notice: String,
        seen: Notice,
        verdict: Verdict,
    },
    /// The conversation was cleared, and has this generation now.
    Clear {
        clear_generation: u64,
    },
    /// The session was purged.
    Forget,
    Watch(watches::Command),
    /// Another session took over the work of this one. `None`: a person goes on here
    /// again. Repeating it changes nothing. The session says it itself, or the host
    /// for a session of the Hub.
    Replaced {
        by: Option<String>,
        /// Of the handoff. An older one changes nothing.
        revision: u64,
    },
    /// The session is to be purged: say when nothing is on its way any more.
    Drain {
        revision: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Done,
    /// Nothing was changed: the transcript has to answer these first.
    Ask {
        questions: Vec<Question>,
    },
    /// Nothing was changed: the rows from here on come first.
    Behind {
        next: u64,
    },
    /// Nothing was changed: there are as many watches as there may be.
    Full,
    /// Stored, but something is still on its way. The host asks again.
    Waiting,
    /// Nothing was changed: the notice is not as it was seen, or was decided about.
    Stale,
}

impl From<handoffs::Handoff> for Command {
    fn from(handoff: handoffs::Handoff) -> Self {
        match handoff {
            handoffs::Handoff::Replaced { by, revision } => Self::Replaced { by, revision },
            handoffs::Handoff::Drain { revision } => Self::Drain { revision },
        }
    }
}

impl From<Page> for Command {
    fn from(page: Page) -> Self {
        Self::Follow {
            from: page.from,
            next: page.next,
            steps: page.steps,
            known: page.known.into_iter().collect(),
            over: page.over,
        }
    }
}

impl Reply {
    /// The answer to [`Command::Follow`].
    ///
    /// # Errors
    /// When it is the answer to something else.
    pub fn followed(self) -> Result<Followed> {
        Ok(match self {
            Self::Done => Followed::Done,
            Self::Ask { questions } => Followed::Ask(questions),
            Self::Behind { next } => Followed::Behind(next),
            other => bail!("a transcript does not lead to {other:?}"),
        })
    }
}

/// What the actor says to `session:<id>`. The operation ID is the one of the
/// command, so the session takes it once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub operation: String,
    pub command: ToSession,
}

/// What `session:<id>` says about a notice. The revision counts the changes of
/// the notice in the session. A report that is not newer than the last one says
/// nothing. `refused` and `late` do not name a state, so their revision does not
/// count: a report of that state may still be on its way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "about", rename_all = "snake_case")]
pub enum Report {
    /// The answer to a `Tell`.
    Told {
        notice: String,
        answer: Answer,
        revision: u64,
    },
    /// The answer to an `Untell`.
    Untold {
        notice: String,
        answer: Answer,
        revision: u64,
    },
    /// It changed since. It may wait again, if it certainly did not leave.
    State {
        notice: String,
        state: NoticeState,
        revision: u64,
    },
}

/// The payload of a wake.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "wake", rename_all = "snake_case")]
enum Wake {
    /// The session did not take the command about this notice.
    Again { notice: String },
    /// A result has waited for others long enough.
    Wave,
    /// The session waits for what is on its way to other sessions.
    Owed,
    /// A watch ends after a day.
    Expire { target: String, prompt: String },
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notices {
    /// Every row of the transcript before this one was read.
    pub next: u64,
    /// Of the conversation, as far as this actor was told.
    #[serde(default)]
    pub clear_generation: u64,
    /// The last handoff that this actor was told of.
    #[serde(default)]
    pub handoff: Option<replaced::Handoff>,
    /// What the session still has to hear.
    #[serde(default)]
    pub owed: replaced::Owed,
    /// Watches on their way to the sessions that took over.
    #[serde(default)]
    pub leaving: Vec<watches::Leaving>,
}

pub mod replaced;
#[cfg(test)]
mod tests;
pub mod watches;
pub mod wave;

pub struct NoticeActor;

/// The rows that the input is about.
pub enum Facts {
    One(Option<Box<Entry>>),
    /// Its session did not take the command. The row has not changed since then.
    Refused(Option<Box<Entry>>, i64),
    Following(Vec<Entry>),
    Watches(watches::Facts),
    None,
}

/// What a turn does to the rows.
enum Change {
    Insert(Entry),
    Update(Entry),
    Forget,
    /// A new one, which counts against the limit.
    BeginWatch(Watch),
    PutWatch(Watch),
    RemoveWatch {
        target: String,
        prompt: String,
    },
}

type Decided = Decision<Notices, Reply>;

impl RustActor for NoticeActor {
    const COMPONENT: &'static str = "notices";
    const PREFIX: &'static str = PREFIX;
    type State = Notices;
    type Command = Command;
    type Facts = Facts;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Facts> {
        let session = session(call)?;
        let input = &by_producer(session, input.clone())?;
        if let Some(relay) = replaced::Relay::of(input)? {
            let entry = rows::one(db, session, relay.notice())?;
            return Ok(Facts::One(entry.map(Box::new)));
        }
        if let Some(event) = watches::Event::of(input)? {
            return Ok(Facts::Watches(watches::facts(db, session, &event)?));
        }
        let one = |notice: &str| Ok(Facts::One(rows::one(db, session, notice)?.map(Box::new)));
        match input {
            ActorInput::Command(
                Command::Tell { notice, .. }
                | Command::Untell { notice, .. }
                | Command::Decide { notice, .. },
            ) => one(notice),
            ActorInput::Command(
                Command::Follow { .. }
                | Command::Clear { .. }
                | Command::Replaced { .. }
                | Command::Drain { .. },
            ) => Ok(Facts::Following(rows::following(db, session)?)),
            ActorInput::Command(Command::Forget) => Ok(Facts::Watches(watches::all(db, session)?)),
            ActorInput::Command(Command::Watch(_)) => bail!("a watch command is a watch event"),
            ActorInput::Delivered(delivered) => match concerns(delivered)? {
                Some(notice) if is_refusal(delivered)? => {
                    let entry = rows::one(db, session, &notice)?.map(Box::new);
                    let since = rows::changed_at(db, session, &notice)?;
                    Ok(Facts::Refused(entry, since.unwrap_or(call.now_ms)))
                }
                Some(notice) => one(&notice),
                None if is_owed(delivered) => Ok(Facts::Following(rows::following(db, session)?)),
                None => Ok(Facts::None),
            },
        }
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Notices>,
        input: ActorInput<Command>,
        facts: Facts,
    ) -> Result<Decided> {
        let mut turn = Turn::new(call, state.unwrap_or_default())?;
        // The host hears the answer at once, and the session as a message.
        let by_session = matches!(input, ActorInput::Delivered(Delivered::Message { .. }));
        let input = by_producer(turn.session, input)?;
        if let Some(relay) = replaced::Relay::of(&input)? {
            let Facts::One(entry) = facts else {
                bail!("missing facts")
            };
            turn.relayed(relay, entry.map(|entry| *entry))?;
            return turn.end();
        }
        if let Facts::Watches(facts) = facts {
            match watches::Event::of(&input)? {
                Some(event) => turn.watch(event, facts)?,
                None => turn.forget(facts)?,
            }
            return turn.end();
        }
        match (input, facts) {
            (ActorInput::Command(tell @ Command::Tell { .. }), Facts::One(entry)) => {
                turn.tell(tell, entry.map(|entry| *entry))?;
            }
            (
                ActorInput::Command(Command::Untell {
                    notice,
                    subject,
                    because,
                }),
                Facts::One(entry),
            ) => turn.untell(notice, subject, because, entry.map(|entry| *entry))?,
            (ActorInput::Command(Command::Decide { seen, verdict, .. }), Facts::One(entry)) => {
                turn.decide(*entry.context("unknown notice")?, &seen, verdict)?
            }
            (ActorInput::Command(follow @ Command::Follow { .. }), Facts::Following(entries)) => {
                turn.follow(follow, entries)?;
            }
            (
                ActorInput::Command(Command::Clear { clear_generation }),
                Facts::Following(entries),
            ) => {
                // The host repeats a Clear after a crash. What the session was told
                // since then belongs to the new conversation.
                if clear_generation > turn.state.clear_generation {
                    turn.state.clear_generation = clear_generation;
                    for entry in entries {
                        turn.clear(entry)?;
                    }
                }
            }
            (
                ActorInput::Command(Command::Replaced { by, revision }),
                Facts::Following(entries),
            ) => turn.replaced(replaced::Handoff { by, revision }, entries, by_session)?,
            (ActorInput::Command(Command::Drain { revision }), Facts::Following(entries)) => {
                turn.drain(revision, &entries, by_session)?;
            }
            (ActorInput::Delivered(_), Facts::Following(entries)) => turn.pay(&entries)?,
            (ActorInput::Delivered(delivered), Facts::One(entry)) => {
                turn.delivered(delivered, entry.map(|entry| *entry))?;
            }
            (ActorInput::Delivered(delivered), Facts::Refused(entry, since_ms)) => {
                turn.waits_since = since_ms;
                turn.delivered(delivered, entry.map(|entry| *entry))?;
            }
            // A session that is gone needs no lease ended.
            (ActorInput::Delivered(_), _) => {}
            (ActorInput::Command(_), _) => bail!("missing facts"),
        }
        turn.end()
    }
}

fn session(call: ActorCall<'_>) -> Result<&str> {
    let id = call.actor.strip_prefix(PREFIX);
    id.filter(|id| !id.is_empty())
        .context("not the notices of a session")
}

/// Whether a notice of this work ends no lease but its own.
pub(super) fn ends_only(ends: Option<&Work>, kind: WorkKind, id: &str) -> bool {
    ends.is_none_or(|work| work.kind == kind && work.id == id)
}

/// What the work itself says about its end is the same as a command of the host.
fn by_producer(session: &str, input: ActorInput<Command>) -> Result<ActorInput<Command>> {
    Ok(match input {
        ActorInput::Delivered(Delivered::Message { from, payload })
            if from.strip_prefix(SESSION) == Some(session) && payload.get("do").is_some() =>
        {
            let command = Command::deserialize(payload)?;
            ensure!(
                matches!(command, Command::Replaced { .. } | Command::Drain { .. }),
                "a session does not say this"
            );
            ActorInput::Command(command)
        }
        ActorInput::Delivered(Delivered::Message { from, payload })
            if [
                task_actor::PREFIX,
                call_actor::PREFIX,
                workflow_actor::PREFIX,
                approvals::PREFIX,
            ]
            .iter()
            .any(|prefix| from.starts_with(prefix)) =>
        {
            let command = Command::deserialize(payload)?;
            ensure!(
                task_actor::commands::may_say(&from, &command)
                    || call_actor::may_say(&from, &command)
                    || workflow_actor::may_say(&from, &command)
                    || approvals::may_say(&from, &command),
                "{from} speaks about other work"
            );
            ActorInput::Command(command)
        }
        input => input,
    })
}

/// The notice that a delivered input is about, if any.
fn concerns(delivered: &Delivered) -> Result<Option<String>> {
    Ok(match delivered {
        Delivered::Message { payload, .. } => match Report::deserialize(payload)? {
            Report::Told { notice, .. }
            | Report::Untold { notice, .. }
            | Report::State { notice, .. } => Some(notice),
        },
        Delivered::Wake { payload, .. } => match Wake::deserialize(payload)? {
            Wake::Again { notice } => Some(notice),
            Wake::Wave | Wake::Owed | Wake::Expire { .. } => None,
        },
        // It is gone, and waits for no answer.
        Delivered::Undelivered { payload, .. }
            if replaced::Answer::deserialize(payload).is_ok() =>
        {
            None
        }
        Delivered::Undelivered { payload, .. } => match Message::deserialize(payload)?.command {
            ToSession::Tell { notice, .. } | ToSession::Untell { notice } => Some(notice),
            _ => None,
        },
        Delivered::Effect { .. } => bail!("this actor has no effects"),
    })
}

fn is_refusal(delivered: &Delivered) -> Result<bool> {
    let Delivered::Message { payload, .. } = delivered else {
        return Ok(false);
    };
    Ok(matches!(
        Report::deserialize(payload)?,
        Report::Told {
            answer: Answer::Refused { .. },
            ..
        } | Report::Untold {
            answer: Answer::Refused { .. },
            ..
        }
    ))
}

fn is_owed(delivered: &Delivered) -> bool {
    matches!(delivered, Delivered::Wake { payload, .. }
        if matches!(Wake::deserialize(payload), Ok(Wake::Owed)))
}

/// One turn, as far as it is decided.
struct Turn<'a> {
    call: ActorCall<'a>,
    session: &'a str,
    /// Of a notice that its session refuses.
    waits_since: i64,
    before: Notices,
    state: Notices,
    changes: Vec<Change>,
    out: Decided,
}

impl<'a> Turn<'a> {
    fn new(call: ActorCall<'a>, state: Notices) -> Result<Self> {
        Ok(Self {
            call,
            session: session(call)?,
            waits_since: call.now_ms,
            before: state.clone(),
            state,
            changes: Vec::new(),
            out: Decision::keep(Reply::Done),
        })
    }

    fn end(self) -> Result<Decided> {
        let Self {
            call,
            session,
            waits_since: _,
            before,
            state,
            changes,
            mut out,
        } = self;
        out.state = (state != before).then_some(state);
        if !changes.is_empty() {
            let (session, at_ms) = (session.to_owned(), call.now_ms);
            out.rows = Some(Box::new(move |home, _| {
                let (notices, watches): (Vec<_>, Vec<_>) = changes
                    .into_iter()
                    .partition(|change| matches!(change, Change::Insert(_) | Change::Update(_)));
                let forget = watches
                    .iter()
                    .any(|change| matches!(change, Change::Forget));
                if forget || !notices.is_empty() {
                    home.core::<NoticeTables, _>(|tx| {
                        if forget {
                            rows::forget(tx, &session)?;
                        }
                        notices.iter().try_for_each(|change| match change {
                            Change::Insert(entry) => rows::insert(tx, &session, entry, at_ms),
                            Change::Update(entry) => rows::update(tx, &session, entry, at_ms),
                            _ => Ok(()),
                        })
                    })?;
                }
                if watches.is_empty() {
                    return Ok(());
                }
                home.core::<WatchTables, _>(|tx| {
                    for change in &watches {
                        match change {
                            Change::BeginWatch(watch) => {
                                watch_rows::put(tx, &session, watch)?;
                                watch_rows::within_limit(tx)?;
                            }
                            Change::PutWatch(watch) => watch_rows::put(tx, &session, watch)?,
                            Change::RemoveWatch { target, prompt } => {
                                watch_rows::remove(tx, &session, target, prompt)?;
                            }
                            _ => {}
                        }
                    }
                    Ok(())
                })
            }));
        }
        Ok(out)
    }

    /// Store the entry if it differs from what it was.
    fn update(&mut self, before: &Entry, mut after: Entry) -> Result<()> {
        if let Some(because) = &after.withdraw {
            let because: Because = serde_json::from_str(because)?;
            if because.knows() {
                after.notice.known(because.end().1);
            }
        }
        if !matches!(after.notice.state, State::Enqueued | State::Accepted) {
            after.left = None;
        }
        if after.notice.state != State::Enqueued {
            after.kept = None;
        }
        self.may_owe(before, &after)?;
        if *before != after {
            self.changes.push(Change::Update(after));
        }
        Ok(())
    }

    fn say_to(&mut self, session: &str, command: ToSession) -> Result<()> {
        let message = Message {
            operation: command.operation_id(session),
            command,
        };
        let recipient = format!("{SESSION}{session}");
        self.out
            .messages
            .push((recipient, serde_json::to_value(message)?));
        Ok(())
    }

    fn say(&mut self, command: ToSession) -> Result<()> {
        self.say_to(self.session, command)
    }

    fn wake(&mut self, at_ms: i64, wake: &Wake) -> Result<()> {
        self.out.wakes.push((at_ms, serde_json::to_value(wake)?));
        Ok(())
    }

    fn tell(&mut self, command: Command, entry: Option<Entry>) -> Result<()> {
        let Command::Tell {
            notice,
            subject,
            text,
            source,
            clear_generation,
            ends,
        } = command
        else {
            bail!("not a notice")
        };
        if let Some(entry) = entry {
            ensure!(entry.subject == subject, "a notice of other work");
            // It was read before anybody told it. Its lease still ends.
            let never_told = !entry.notice.follows() && entry.tell.is_none();
            if let Some(work) = ends.filter(|_| never_told) {
                self.say(ToSession::End { work })?;
            }
            return Ok(());
        }
        let kept = Kept {
            text,
            source: serde_json::to_value(source)?,
            had: Vec::new(),
        };
        self.first_told(new(notice, subject), kept, Some(clear_generation), ends)
    }

    /// Tell the session a notice that has no row here yet.
    fn first_told(
        &mut self,
        mut entry: Entry,
        kept: Kept,
        clear_generation: Option<u64>,
        ends: Option<Work>,
    ) -> Result<()> {
        let tell = ToSession::Tell {
            notice: entry.id.clone(),
            text: kept.text.clone(),
            source: NoticeSource::deserialize(&kept.source)?,
            clear_generation,
            ends,
        };
        entry.tell = Some(serde_json::to_string(&tell)?);
        entry.kept = Some(kept);
        self.say(tell)?;
        self.leave(&mut entry)?;
        self.changes.push(Change::Insert(entry));
        Ok(())
    }

    fn untell(
        &mut self,
        notice: String,
        subject: String,
        because: Because,
        entry: Option<Entry>,
    ) -> Result<()> {
        let Some(before) = entry else {
            let mut entry = new(notice, subject);
            let (state, reason) = because.end();
            entry.notice.end(state, reason);
            self.changes.push(Change::Insert(entry));
            return Ok(());
        };
        ensure!(before.subject == subject, "a notice of other work");
        let open = before.notice.state == State::Enqueued;
        let nothing_new = if open {
            before.withdraw.is_some()
        } else {
            !because.knows()
        };
        if nothing_new {
            return Ok(());
        }
        let mut entry = before.clone();
        entry.withdraw = Some(serde_json::to_string(&because)?);
        if open && (before.left == Some(Left::Unsent) || before.moving == Some(Moving::Held)) {
            // No worker has it, and its session was never told or gave it back.
            let (end, reason) = because.end();
            entry.notice.end(end, reason);
            return self.update(&before, entry);
        }
        if before.notice.state != State::Consumed {
            self.update(&before, entry)?;
        }
        // The session does not know one that the last Controller handed out, so it
        // would say that it never left. The recovery ends that one.
        // One that was passed on has gone from there.
        let passed = matches!(before.moving, Some(Moving::To(_)));
        if open && !passed && before.left != Some(Left::HandedOut) {
            self.say(ToSession::Untell { notice })?;
        }
        Ok(())
    }

    /// The conversation was cleared. The session still hears of the end of a call,
    /// but not of a command or a workflow, as today.
    fn clear(&mut self, before: Entry) -> Result<()> {
        let mut entry = before.clone();
        entry.notice.clear();
        let kind = NoticeKind::from_cmid(&entry.id);
        let dropped = matches!(
            kind,
            Some(NoticeKind::BackgroundCommand | NoticeKind::Workflow)
        );
        if dropped && entry.notice.state == State::Enqueued {
            let (end, reason) = Because::Cleared.end();
            if entry.left.is_some() || entry.moving == Some(Moving::Held) {
                // Its session does not know it, and nobody hands it out any more.
                entry.notice.end(end, reason);
            } else if matches!(entry.moving, Some(Moving::To(_))) {
                // It belongs to another conversation now.
            } else if entry.withdraw.is_none() {
                entry.withdraw = Some(serde_json::to_string(&Because::Cleared)?);
                let notice = entry.id.clone();
                self.say(ToSession::Untell { notice })?;
            }
        }
        self.update(&before, entry)
    }

    /// Sends the one message that is due, or nothing.
    fn decide(&mut self, before: Entry, seen: &Notice, verdict: Verdict) -> Result<()> {
        if before.left.is_none() || before.notice != *seen {
            self.out.reply = Reply::Stale;
            return Ok(());
        }
        let mut entry = before.clone();
        match verdict {
            Verdict::Is { notice } => {
                ensure!(
                    notice.delivery == seen.delivery && notice.state != State::Enqueued,
                    "this does not say what became of it"
                );
                entry.notice = notice;
                entry.left = Some(Left::Arrived);
            }
            Verdict::Tell {
                text,
                clear_generation,
            } => {
                ensure!(before.left == Some(Left::Unsent), "a worker may have it");
                entry.left = None;
                // Taken back already: the session is asked, and its answer ends it.
                if entry.withdraw.is_none() {
                    let source = source(&entry.id)?;
                    let kept = Kept {
                        text: text.clone(),
                        source: serde_json::to_value(source)?,
                        had: Vec::new(),
                    };
                    let tell = ToSession::Tell {
                        notice: entry.id.clone(),
                        text,
                        source,
                        clear_generation: Some(clear_generation),
                        ends: None,
                    };
                    entry.tell = Some(serde_json::to_string(&tell)?);
                    entry.kept = Some(kept);
                    self.say(tell)?;
                    self.leave(&mut entry)?;
                }
            }
        }
        self.update(&before, entry)
    }

    fn follow(&mut self, command: Command, entries: Vec<Entry>) -> Result<()> {
        let Command::Follow {
            from,
            next,
            steps,
            known,
            over,
        } = command
        else {
            bail!("not a part of the transcript")
        };
        let read = self.state.next;
        ensure!(from <= next, "rows in the wrong order");
        // Without an open notice nobody misses the rows in between.
        if from > read && !entries.is_empty() {
            self.out.reply = Reply::Behind { next: read };
            return Ok(());
        }
        let known: Answers = known.into_iter().collect();
        let mut notices: Vec<Notice> = entries.iter().map(|entry| entry.notice.clone()).collect();
        let mut questions = Vec::new();
        for step in &steps {
            questions.extend(project(&mut notices, step, &known));
        }
        if !questions.is_empty() {
            self.out.reply = Reply::Ask { questions };
            return Ok(());
        }
        for (before, notice) in entries.into_iter().zip(notices) {
            let mut entry = Entry {
                notice,
                ..before.clone()
            };
            // Only what was over before the read, and only with every row seen.
            if entry.turn_over && next >= read && over.contains(&entry.id) {
                entry
                    .notice
                    .end(State::Unknown, crate::store::ECHO_UNREADABLE);
            }
            self.update(&before, entry)?;
        }
        self.state.next = read.max(next);
        Ok(())
    }

    fn delivered(&mut self, delivered: Delivered, entry: Option<Entry>) -> Result<()> {
        // The rows of a purged session are gone, and late answers with them.
        let Some(entry) = entry else {
            return Ok(());
        };
        match delivered {
            Delivered::Message { from, payload } => {
                ensure!(
                    from.strip_prefix(SESSION) == Some(self.session),
                    "only the session itself knows"
                );
                self.reported(entry, Report::deserialize(payload)?)
            }
            Delivered::Wake { .. } => self.again(&entry),
            Delivered::Undelivered { payload, .. } => {
                match Message::deserialize(payload)?.command {
                    // Nobody has it, so nobody sends it.
                    ToSession::Tell { .. } => self.reached(entry, NoticeState::Withdrawn),
                    // The session may have sent it before it was deleted.
                    _ => Ok(()),
                }
            }
            Delivered::Effect { .. } => bail!("this actor has no effects"),
        }
    }

    fn reported(&mut self, mut entry: Entry, report: Report) -> Result<()> {
        if matches!(entry.moving, Some(Moving::Held | Moving::To(_))) {
            // The session has given it back. That was its last word.
            return Ok(());
        }
        let revision = match report {
            Report::Told {
                answer: Answer::Refused { reason },
                ..
            } => {
                return if reason == Refusal::Deleted {
                    self.reached(entry, NoticeState::Withdrawn)
                } else {
                    self.ask_again(entry.id, reason)
                };
            }
            // It sends nothing more, but may have sent this.
            Report::Untold {
                answer:
                    Answer::Refused {
                        reason: Refusal::Deleted,
                    },
                ..
            } => return Ok(()),
            Report::Untold {
                answer: Answer::Refused { reason },
                ..
            } => return self.ask_again(entry.id, reason),
            // It is on its way or was sent. The session remembers the command:
            // if the notice did not leave, it is withdrawn then.
            Report::Untold {
                answer: Answer::Late,
                ..
            } => return Ok(()),
            Report::Told { revision, .. }
            | Report::Untold { revision, .. }
            | Report::State { revision, .. } => revision,
        };
        if revision <= entry.revision {
            return Ok(());
        }
        let before = entry.clone();
        entry.revision = revision;
        let state = match report {
            Report::Told { answer, .. } => match told(answer)? {
                Some(state) => state,
                None => bail!("no refusal, and not taken"),
            },
            Report::Untold { answer, .. } => match answer {
                Answer::Withdrawn => NoticeState::Withdrawn,
                other => bail!("unexpected answer to untell: {other:?}"),
            },
            Report::State { state, .. } => state,
        };
        self.changed_to(&before, entry, state)
    }

    /// A refusal is not stored, so the same command is decided anew. It may last for
    /// ever: each time it waits as long again as it did already.
    fn ask_again(&mut self, notice: String, reason: Refusal) -> Result<()> {
        let first = match reason {
            Refusal::Reserved => HELD_MS,
            _ => REFUSED_MS,
        };
        let waited = self.call.now_ms.saturating_sub(self.waits_since);
        let after = waited.clamp(first, LONGEST_WAIT_MS);
        let at_ms = self.call.now_ms.saturating_add(after);
        self.wake(at_ms, &Wake::Again { notice })
    }

    /// The session said that it did not take the command. Give it again.
    fn again(&mut self, entry: &Entry) -> Result<()> {
        if entry.notice.state != State::Enqueued {
            return Ok(());
        }
        if matches!(entry.moving, Some(Moving::Held | Moving::To(_))) {
            return Ok(());
        }
        if entry.withdraw.is_some() || entry.moving.is_some() {
            let notice = entry.id.clone();
            self.say(ToSession::Untell { notice })?;
        } else if let Some(tell) = &entry.tell {
            self.say(serde_json::from_str(tell)?)?;
        }
        Ok(())
    }

    fn reached(&mut self, entry: Entry, state: NoticeState) -> Result<()> {
        let before = entry.clone();
        self.changed_to(&before, entry, state)
    }

    fn changed_to(&mut self, before: &Entry, entry: Entry, state: NoticeState) -> Result<()> {
        let (entry, never_taken) = if state == NoticeState::Withdrawn
            && entry.moving.is_some()
            && entry.withdraw.is_none()
        {
            self.given_back(entry)?
        } else {
            after(entry, state)?
        };
        self.update(before, entry)?;
        // The lease would have ended with the notice.
        if let Some(tell) = never_taken
            && let ToSession::Tell {
                ends: Some(work), ..
            } = serde_json::from_str(&tell)?
        {
            self.say(ToSession::End { work })?;
        }
        Ok(())
    }
}

/// The entry once its session has said `state`, and its `Tell` if the session
/// never took that.
fn after(mut entry: Entry, state: NoticeState) -> Result<(Entry, Option<String>)> {
    match settled(state) {
        Settled::Open => {}
        Settled::ByTranscript => entry.turn_over = true,
        Settled::Ended(end, reason) => {
            let (end, reason) = match &entry.withdraw {
                Some(because) if state == NoticeState::Withdrawn => {
                    serde_json::from_str::<Because>(because)?.end()
                }
                _ => (end, reason),
            };
            entry.notice.end(end, reason);
        }
        Settled::NeverTaken => bail!("the session took {} and does not know it", entry.id),
    }
    let tell = entry.tell.take();
    Ok((entry, tell.filter(|_| state == NoticeState::Withdrawn)))
}

/// Who the agent hears an imported notice from.
fn source(notice: &str) -> Result<NoticeSource> {
    Ok(match NoticeKind::from_cmid(notice) {
        Some(NoticeKind::Call) => NoticeSource::ManagedCall,
        Some(NoticeKind::BackgroundCommand) => NoticeSource::BackgroundCommand,
        Some(NoticeKind::Workflow) => NoticeSource::Workflow,
        Some(NoticeKind::Peer) => NoticeSource::SessionNotice,
        Some(NoticeKind::Approval) => NoticeSource::ApprovalNotice,
        Some(NoticeKind::Subagent | NoticeKind::Swarm) | None => bail!("{notice} does not move"),
    })
}

fn new(notice: String, subject: String) -> Entry {
    Entry {
        notice: Notice {
            delivery: notice.clone(),
            state: State::Enqueued,
            echo_seq: None,
            reason: None,
        },
        id: notice,
        subject,
        tell: None,
        withdraw: None,
        turn_over: false,
        revision: 0,
        left: None,
        kept: None,
        moving: None,
    }
}
