//! What a session gets without anybody waiting for its answer: its wakes, the
//! end of its effects, and the messages of actors that work for it.
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Command, Known, Refused, Reply, SessionActor, Text, Turn, dispatch, done, entry, prompt_effect,
    timers,
};
use crate::{
    actor_ledger::{Connection, CoreTx},
    actor_runtime::{ActorInput, Decision, Delivered, PASSES, UNSTARTED},
    core::MANAGED_CALL_CMID_PREFIX,
    matrix_session_rules::{
        session::{
            Command as Rule, Context, Event, Facts, Input, LeaseAsk, NoticeRow, Refusal, Sent,
            Stage, State,
        },
        work::{
            Answer, Command as ToSession, LeaseState, NoticeState, Refusal as NoWork, Role, Work,
            WorkKind,
        },
    },
    server::{
        call_actor,
        notice_actor::{self, Message, Report},
        task_actor,
    },
    session_rows::{self as rows, SessionTables},
    store::notices::watches,
};

fn prompt_epoch(session: &str, generation: u64, effect_id: &str) -> Option<u64> {
    let epoch = effect_id.rsplit_once('/')?.1.parse().ok()?;
    (prompt_effect(session, generation, epoch) == effect_id).then_some(epoch)
}

/// The ledger's report on the effect that sends a prompt.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ended {
    effect_id: String,
    outcome: String,
    #[serde(default)]
    result: Value,
}

impl Ended {
    /// Only a clear word counts as "not sent", and only for a prompt that still
    /// `leaves`: the actor of a held session already knows that it may have left
    /// before this ledger was copied, which the lane cannot see.
    fn rule(&self, epoch: u64, leaves: bool, open: bool) -> Rule {
        let says = |name| self.result.get(name).and_then(Value::as_bool);
        let dropped = self.outcome == "not_applied" && says(dispatch::DROPPED) == Some(true);
        // The word that the agent has it came first, and nothing was written.
        if dropped && says(dispatch::SHOWN) == Some(true) {
            let (retired, over) = (false, Some(epoch));
            return if open {
                Rule::Dropped { epoch, retired }
            } else {
                Rule::Over { epoch: over }
            };
        }
        match self.outcome.as_str() {
            "applied" => Rule::Delivered {
                epoch,
                from_seq: self.result.get(dispatch::FROM_SEQ).and_then(Value::as_u64),
            },
            _ if !leaves => Rule::Unconfirmed { epoch },
            _ if dropped => Rule::Dropped {
                epoch,
                retired: says(dispatch::RETIRED) == Some(true),
            },
            "not_applied" => Rule::Returned {
                epoch,
                keeps_request: says(dispatch::KEEPS_REQUEST).unwrap_or(true),
                passes: says(PASSES) == Some(true),
                reason: (self.result.get("reason").and_then(Value::as_str)).map(str::to_owned),
            },
            _ => Rule::Unconfirmed { epoch },
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct LeaseDue {
    pub work: Work,
    pub generation: u64,
}

/// Every payload of a wake.
#[derive(Deserialize)]
#[serde(untagged)]
enum Woken {
    Draft(timers::Due),
    Wakeup(timers::WakeupDue),
    Lease(LeaseDue),
}

/// What becomes of a timer that comes due while the Trash has the session, or
/// before the actor has heard of the restore.
enum InTrash {
    /// The move there is only reserved, or it is being deleted, which may fail.
    Later(Box<Decision<Value, Reply>>),
    Kept,
}

/// When such a timer comes again. Nobody tells the actor of the end.
const RESERVED_MS: i64 = 2_000;
/// The same for one that may not enter.
const CLOSED_MS: i64 = 60_000;

impl SessionActor {
    fn in_trash(
        &self,
        due: &Woken,
        payload: &Value,
        now_ms: i64,
        state: &State,
    ) -> Option<InTrash> {
        // Without a Hub the end of the reservation arms the timers again.
        let trash = &state.trash;
        if self.hub.is_none() || matches!(due, Woken::Lease(_)) {
            return None;
        }
        if !trash.closing && (trash.trashed.is_some() || state.restored) {
            return Some(InTrash::Kept);
        }
        (trash.moving || trash.closing).then(|| {
            let mut later = Decision::keep(done());
            later.wakes = vec![(now_ms + RESERVED_MS, payload.clone())];
            InTrash::Later(Box::new(later))
        })
    }
}

impl Woken {
    const fn generation(&self) -> u64 {
        match self {
            Self::Draft(due) => due.generation,
            Self::Wakeup(due) => due.generation,
            Self::Lease(due) => due.generation,
        }
    }

    /// `retires`: the agent of the session wakes itself.
    fn rule(self, session: &str, retires: bool) -> Rule {
        match self {
            Self::Wakeup(due) if retires => Rule::RetireWakeup {
                id: due.wakeup,
                at_ms: due.at_ms,
            },
            Self::Wakeup(due) => Rule::WakeupDue {
                cmid: timers::wakeup_cmid(session, due.at_ms),
                id: due.wakeup,
                at_ms: due.at_ms,
            },
            Self::Draft(due) => Rule::DraftDue {
                id: due.draft,
                at_ms: Some(due.at_ms),
            },
            // Only one that is still open can be due.
            Self::Lease(due) => Rule::Lease {
                work: due.work,
                ask: LeaseAsk::Due,
                stored: LeaseState::Unknown,
            },
        }
    }
}

/// What the rows say of the work and the notice that a command is about.
pub(super) struct Rows {
    lease: LeaseState,
    /// The session whose notices keep the watch that has this lease.
    holder: Option<String>,
    pub notice: Option<NoticeRow>,
}

impl Default for Rows {
    fn default() -> Self {
        Self {
            lease: LeaseState::Unknown,
            holder: None,
            notice: None,
        }
    }
}

pub(super) fn lease(db: &Connection, session: &str, work: &Work) -> Result<LeaseState> {
    let row = rows::lease(db, session, work.kind.name(), &work.id)?;
    LeaseState::of_row(row.as_deref()).context("an unknown state of a lease")
}

pub(super) fn notice(db: &Connection, session: &str, notice: &str) -> Result<Option<NoticeRow>> {
    let row = rows::notice(db, session, notice)?;
    row.map(|row| {
        Ok(NoticeRow {
            state: NoticeState::of_row(&row.state).context("an unknown state of a notice")?,
            revision: row.revision,
            untold: row.untold,
            reports: row.reports,
            clear_generation: row.clear_generation,
            from_seq: row.from_seq,
        })
    })
    .transpose()
}

pub(super) fn set_notice(
    tx: &CoreTx<'_, SessionTables>,
    session: &str,
    notice: &str,
    row: NoticeRow,
    at_ms: i64,
) -> Result<()> {
    let row = rows::Notice {
        state: (row.state.name())
            .context("a notice without a state")?
            .to_owned(),
        revision: row.revision,
        untold: row.untold,
        reports: row.reports,
        clear_generation: row.clear_generation,
        from_seq: row.from_seq,
    };
    rows::set_notice(tx, session, notice, &row, at_ms)
}

/// What work wants of the session with this input.
pub(super) fn asked(input: &ActorInput<Command>) -> Result<Option<ToSession>> {
    Ok(match input {
        ActorInput::Command(Command::Work { command, .. }) => Some(command.clone()),
        ActorInput::Delivered(Delivered::Message { payload, .. }) => {
            let command = Message::deserialize(payload)?.command;
            let prompt = matches!(command, ToSession::Round { .. } | ToSession::Drop { .. });
            ensure!(
                !prompt,
                "whoever gives a call its prompt waits for the answer"
            );
            Some(command)
        }
        _ => None,
    })
}

/// Whether the actor `from` may ask this of `session`: about its own work only.
fn may_say(from: &str, session: &str, command: &ToSession) -> bool {
    let notices = from.strip_prefix(notice_actor::PREFIX);
    let work = match command {
        ToSession::Tell { .. } | ToSession::Untell { .. } => return notices == Some(session),
        // They end the lease of any work whose notice they kept.
        ToSession::End { .. } if notices == Some(session) => return true,
        ToSession::Lease { work, .. }
        | ToSession::Keep { work }
        | ToSession::Cleanup { work }
        | ToSession::End { work } => work,
        ToSession::Round { .. } | ToSession::Drop { .. } => return false,
    };
    let is = |prefix| from.strip_prefix(prefix) == Some(work.id.as_str());
    match work.kind {
        WorkKind::Call => is(call_actor::PREFIX),
        WorkKind::Command => is(task_actor::PREFIX),
        // The notices of the session that watches keep the watch, and its target has
        // the same lease. `may_end` compares the two.
        WorkKind::Watch => notices.is_some(),
        // The Controller asks for these itself.
        WorkKind::Workflow | WorkKind::Subagent | WorkKind::Swarm | WorkKind::Automation => false,
    }
}

/// Whether nobody else keeps the watch that this ends. A session that gave its watch
/// away ends its own lease only. What it said before that may arrive later, and does
/// no harm.
fn may_end(
    from: &str,
    session: &str,
    command: &ToSession,
    holder: Option<&str>,
    state: &State,
) -> bool {
    let work = match command {
        ToSession::End { work } => Some(work),
        ToSession::Tell { ends, .. } => ends.as_ref(),
        _ => None,
    };
    let (Some(holder), Some(work)) = (holder, work) else {
        return true;
    };
    let from = from.strip_prefix(notice_actor::PREFIX);
    let lease = state.leases.iter().find(|lease| lease.work == *work);
    let own = from == Some(session) && lease.is_none_or(|lease| lease.role == Role::Owner);
    from == Some(holder) || own
}

/// The message ID of a wakeup whose time has come.
pub(super) fn wakes_as(session: &str, input: &ActorInput<Command>) -> Option<String> {
    let ActorInput::Delivered(Delivered::Wake { payload, .. }) = input else {
        return None;
    };
    match Woken::deserialize(payload).ok()? {
        Woken::Wakeup(due) => Some(timers::wakeup_cmid(session, due.at_ms)),
        _ => None,
    }
}

/// The message ID of the one prompt of a call.
pub(super) fn round(call: &str) -> String {
    format!("{MANAGED_CALL_CMID_PREFIX}{call}")
}

/// The message ID that the session keeps account of for this command.
pub(super) fn told(command: &ToSession) -> Option<String> {
    match command {
        ToSession::Tell { notice, .. } | ToSession::Untell { notice } => Some(notice.clone()),
        ToSession::Round { call, .. } | ToSession::Drop { call } => Some(round(call)),
        _ => None,
    }
}

/// The work whose lease this changes.
fn about(command: &ToSession) -> Option<&Work> {
    match command {
        ToSession::Lease { work, .. }
        | ToSession::Keep { work }
        | ToSession::Cleanup { work }
        | ToSession::End { work } => Some(work),
        ToSession::Tell { ends, .. } => ends.as_ref(),
        _ => None,
    }
}

impl Rows {
    pub fn read(db: &Connection, session: &str, command: &ToSession) -> Result<Self> {
        let work = about(command);
        let told = told(command);
        let lease = work.map(|work| lease(db, session, work)).transpose()?;
        let notice = told.map(|id| notice(db, session, &id)).transpose()?;
        let watch = work.filter(|work| work.kind == WorkKind::Watch);
        let holder = watch
            .map(|work| watches::holder(db, &work.id))
            .transpose()?;
        Ok(Self {
            lease: lease.unwrap_or(LeaseState::Unknown),
            holder: holder.flatten(),
            notice: notice.flatten(),
        })
    }

    /// The session has this notice or this lease, so it hears a repeat.
    pub fn is_known(&self, command: &ToSession) -> bool {
        match command {
            ToSession::Lease { .. } => self.lease != LeaseState::Unknown,
            _ => self.notice.is_some(),
        }
    }

    pub fn rule(self, command: ToSession, reports: bool) -> (Rule, Option<Text>) {
        let Self {
            lease: stored,
            notice: row,
            holder: _,
        } = self;
        let ask = |work, ask| Rule::Lease { work, ask, stored };
        match command {
            ToSession::Lease {
                work,
                role,
                deadline_ms,
            } => (ask(work, LeaseAsk::Grant { role, deadline_ms }), None),
            ToSession::Keep { work } => (ask(work, LeaseAsk::Keep), None),
            ToSession::Cleanup { work } => (ask(work, LeaseAsk::Cleanup), None),
            ToSession::End { work } => (ask(work, LeaseAsk::End), None),
            ToSession::Tell {
                notice,
                text,
                source,
                clear_generation,
                ends,
            } => {
                let rule = Rule::Tell {
                    notice,
                    source,
                    clear_generation,
                    ends: ends.map(|work| (work, stored)),
                    reports,
                    stored: row,
                };
                let content = Vec::new();
                (rule, Some(Text { text, content }))
            }
            ToSession::Untell { notice } => {
                let rule = Rule::Untell {
                    notice,
                    reports,
                    stored: row,
                };
                (rule, None)
            }
            ToSession::Round { call, text } => {
                let cmid = round(&call);
                let rule = Rule::Round {
                    call,
                    cmid,
                    stored: row,
                };
                let content = Vec::new();
                (rule, Some(Text { text, content }))
            }
            ToSession::Drop { call } => {
                let cmid = round(&call);
                (Rule::Drop { cmid, stored: row }, None)
            }
        }
    }
}

/// What the session says to `command`, if it did not take it before.
pub(super) fn answer(command: &ToSession, events: &[Event], state: &State) -> Option<Answer> {
    events.iter().find_map(|event| match (command, event) {
        (ToSession::Tell { .. } | ToSession::Untell { .. }, _) => match event {
            Event::NoticeAnswered { answer, .. } => Some(*answer),
            _ => None,
        },
        (ToSession::Round { .. } | ToSession::Drop { .. }, _) => match event {
            Event::NoticeAnswered { answer, .. } => Some(match answer {
                Answer::Queued => Answer::Taken,
                Answer::Withdrawn => Answer::NeverStarted,
                other => *other,
            }),
            _ => None,
        },
        (_, Event::Lease { state: lease, .. }) => match lease {
            LeaseState::Granted => Some(Answer::Granted {
                born_at_ms: state.identity.born_at_ms,
                clear_generation: state.clear_generation,
            }),
            LeaseState::Kept => Some(Answer::Kept),
            LeaseState::Cleanup => Some(Answer::CleaningUp),
            LeaseState::Ended => Some(Answer::Ended),
            LeaseState::Unknown => None,
        },
        _ => None,
    })
}

/// To the actor of the session's notices.
fn say(session: &str, report: &Report) -> Result<(String, Value)> {
    let recipient = format!("{}{session}", notice_actor::PREFIX);
    Ok((recipient, serde_json::to_value(report)?))
}

/// The answer to a command about a notice, if it is one.
fn answered(command: &ToSession, answer: Answer, revision: u64) -> Option<Report> {
    match command {
        ToSession::Tell { notice, .. } => Some(Report::Told {
            notice: notice.clone(),
            answer,
            revision,
        }),
        ToSession::Untell { notice } => Some(Report::Untold {
            notice: notice.clone(),
            answer,
            revision,
        }),
        _ => None,
    }
}

impl Turn<'_> {
    /// What the actor of the notices hears of this turn.
    pub(super) fn reports(&self, events: &[Event]) -> Result<Vec<(String, Value)>> {
        let asked = self.asked.as_ref().filter(|_| self.by_message);
        let reports = events.iter().filter_map(|event| match event {
            Event::NoticeAnswered {
                answer, revision, ..
            } => answered(asked?, *answer, *revision),
            Event::NoticeChanged {
                notice,
                state,
                revision,
                reports: true,
            } => Some(Report::State {
                notice: notice.clone(),
                state: *state,
                revision: *revision,
            }),
            _ => None,
        });
        reports.map(|report| say(self.id, &report)).collect()
    }
}

impl SessionActor {
    /// Nothing leaves by a delivery: it sees no worker, and the Controller lets
    /// the queue go on.
    pub(super) fn delivered(
        &self,
        id: &str,
        now_ms: i64,
        state: Option<Value>,
        delivered: Delivered,
        known: Known,
    ) -> Result<Decision<Value, Reply>> {
        let mut facts = Facts {
            open: false,
            unread: false,
            context: Context::Open,
            known: known.messages,
            prompts_held: known.prompts_held,
        };
        let turn = |generation, asked: Option<ToSession>| -> Result<Turn<'_>> {
            Ok(Turn {
                actor: self,
                supervision: None,
                by_message: asked.is_some(),
                unstarted: false,
                asked,
                id,
                generation,
                now_ms,
                before: self.before(id, state)?,
            })
        };
        let (turn, command, text) = match delivered {
            Delivered::Wake { payload, .. } => {
                let due = Woken::deserialize(&payload)?;
                // The session went back to the Hub, and its timers with it.
                let Some(generation) = known.generation.filter(|now| *now == due.generation())
                else {
                    return Ok(Decision::keep(done()));
                };
                let turn = turn(generation, None)?;
                match self.in_trash(&due, &payload, now_ms, &turn.before) {
                    Some(InTrash::Later(later)) => return Ok(*later),
                    // As in the Hub: it is kept, and only a person sends it.
                    Some(InTrash::Kept) => {
                        let hub = self.hub.as_ref();
                        if hub.is_some_and(|hub| hub.handoff_successor(id).is_some()) {
                            facts.context = Context::TakenOver;
                        }
                        let command = Rule::KeepMissed;
                        return turn.decide(Input { facts, command }, None, None, None);
                    }
                    None => {}
                }
                if let Woken::Draft(due) = &due
                    && let Some(later) = self.waits_its_turn(id, now_ms, due, &turn.before)?
                {
                    return Ok(later);
                }
                if let Woken::Wakeup(due) = &due {
                    if let Some(later) = self.wakeup_waits(id, now_ms, due, &turn.before)? {
                        return Ok(later);
                    }
                    // It belongs to the session that took over.
                    let hub = self.hub.as_ref();
                    if hub.is_some_and(|hub| hub.handoff_successor(id).is_some()) {
                        facts.context = Context::TakenOver;
                    }
                }
                let retires = self.hub.as_ref().is_some_and(|hub| hub.wakes_itself(id));
                let rule = due.rule(id, retires);
                if let Err(refused) = self.may_enter(id, entry::of_rule(&rule, None, false)) {
                    // It keeps its time and comes again.
                    tracing::warn!(session = id, %refused, "a timer waits");
                    let mut later = Decision::keep(done());
                    later.wakes = vec![(now_ms + CLOSED_MS, payload)];
                    return Ok(later);
                }
                (turn, rule, None)
            }
            Delivered::Effect { payload } => {
                let ended = Ended::deserialize(&payload)?;
                // A prompt from before the session went to the Hub and back is
                // not this one, whatever its number is.
                let Some((generation, epoch)) = (known.generation)
                    .and_then(|now| Some((now, prompt_epoch(id, now, &ended.effect_id)?)))
                else {
                    return Ok(Decision::keep(done()));
                };
                let mut turn = turn(generation, None)?;
                let unstarted = ended.result.get(UNSTARTED).and_then(Value::as_bool);
                turn.unstarted = unstarted == Some(true);
                let sent = turn.before.sent.as_ref();
                let sent = sent.filter(|sent| sent.epoch == epoch);
                let leaves = sent.is_some_and(|sent| sent.stage == Stage::Leaving);
                let rule = ended.rule(epoch, leaves, sent.is_some());
                (turn, rule, None)
            }
            Delivered::Message { from, payload } => {
                let mut command = Message::deserialize(&payload)?.command;
                ensure!(may_say(&from, id, &command), "{from} speaks of other work");
                // The Hub has it now, and whoever moves it takes care of them.
                let Some(generation) = known.generation else {
                    return match command {
                        ToSession::Untell { notice } => {
                            let used = facts.known.contains(&notice);
                            taken_back(id, notice, known.work.notice, used, now_ms)
                        }
                        command => refuse(id, &command, NoWork::Reserved),
                    };
                };
                let turn = turn(generation, Some(command.clone()))?;
                let holder = known.work.holder.as_deref();
                if !may_end(&from, id, &command, holder, &turn.before) {
                    // It can come late from a session that watched before. A repeat
                    // would change nothing, so the turn takes it.
                    tracing::warn!(
                        session = id,
                        from,
                        "Kept the lease of a watch that another session keeps"
                    );
                    match &mut command {
                        // The notice itself is right.
                        ToSession::Tell { ends, .. } => *ends = None,
                        _ => return Ok(Decision::keep(done())),
                    }
                }
                if !known.work.is_known(&command)
                    && let Err(refused) = self.may_enter(id, entry::of_work(&command))
                {
                    tracing::warn!(session = id, from, %refused, "work is not taken");
                    return refuse(id, &command, NoWork::Reserved);
                }
                let (rule, text) = known.work.rule(command, true);
                (turn, rule, text)
            }
            // Nobody keeps the notices of this session, so nobody asks.
            Delivered::Undelivered { .. } => return Ok(Decision::keep(done())),
        };
        let asked = turn.asked.clone();
        match turn.decide(Input { facts, command }, text, None, None) {
            Err(error) => match (error.downcast_ref::<Refused>(), asked) {
                (Some(Refused(Refusal::Work(reason))), Some(asked)) => refuse(id, &asked, *reason),
                // A refused wake is over, and its draft keeps its time. Of an
                // effect, better evidence came first.
                (Some(_), None) => Ok(Decision::keep(done())),
                _ => Err(error),
            },
            decided => decided,
        }
    }
}

/// Take a notice back while the Hub has the session. It got every notice that moved
/// through this actor, or never. And it came back only once nothing could happen to
/// one of them any more. So the row says all. Without one it was never told, unless
/// its message ID was `used`: then it may have arrived.
fn taken_back(
    id: &str,
    notice: String,
    row: Option<NoticeRow>,
    used: bool,
    now_ms: i64,
) -> Result<Decision<Value, Reply>> {
    let mut decision = Decision::keep(done());
    let row = row.unwrap_or_else(|| {
        // It is remembered, so that a later `Tell` queues nothing.
        let row = NoticeRow {
            state: if used {
                NoticeState::Unconfirmed
            } else {
                NoticeState::Withdrawn
            },
            revision: 1,
            untold: true,
            reports: true,
            clear_generation: 0,
            from_seq: None,
        };
        let (session, notice) = (id.to_owned(), notice.clone());
        decision.rows = Some(Box::new(move |home, _| {
            home.core::<SessionTables, _>(|tx| set_notice(tx, &session, &notice, row, now_ms))
        }));
        row
    });
    let answer = match row.state {
        NoticeState::Withdrawn | NoticeState::Dropped => Answer::Withdrawn,
        _ => Answer::Late,
    };
    let report = answered(&ToSession::Untell { notice }, answer, row.revision);
    let report = report.map(|report| say(id, &report)).transpose()?;
    decision.messages = report.into_iter().collect();
    Ok(decision)
}

/// Nothing is stored, and whoever told a notice asks again.
fn refuse(id: &str, command: &ToSession, reason: NoWork) -> Result<Decision<Value, Reply>> {
    let refused = answered(command, Answer::Refused { reason }, 0);
    let mut decision = Decision::keep(done());
    decision.messages = refused
        .map(|report| say(id, &report))
        .transpose()?
        .into_iter()
        .collect();
    Ok(decision)
}
