//! The `session:<id>` actor (Stage 7 of `chg-n24pzc-hub-sunset`). It connects
//! the rules of a session to the ledger: its state, its rows and the effect
//! that sends a prompt, and hears from that effect what became of it. Nothing
//! outside tests adds it, or the handler in `dispatch`, to a Home yet.
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use crate::actor_ledger::{Connection, EffectClass, LocalCas, TransitionPriority};
use crate::actor_runtime::{
    ActorCall, ActorInput, ActorPackExecutor, ActorRuntimeHost, AfterCommit, Decision, Delivered,
    NewEffect, PASSES, RustActor, Turn as HostTurn,
};
use crate::core::{ActorView, ActorWay, Hub, attempt_cmid, is_attempt_cmid};
use crate::home_admission::AdmissionOrigin;
use crate::matrix_session_rules::{
    Now, Rules as _, Status,
    session::{
        Command as Rule, Context, Effect, Event, Facts, Identity, Input, Item, Kind, LeaseAsk, New,
        Origin, Refusal, Sent, Session, Settings, Stage, State, Text as Given,
    },
    snapshot,
    transfer::Record,
    work::{LeaseState, Work},
};
use crate::session_rows::{self as rows, Body, ClientId, PromptKey, SessionTables, Use};
use crate::superagent::DispatchContext;

pub mod commands;
pub mod dispatch;
pub mod evidence;
pub mod import;
pub mod moving;
pub mod queue;
pub mod reports;
mod shown;
mod timers;
pub mod transfers;

const PREFIX: &str = "session:";
/// A client that could not deliver a prompt saves it as a draft, whose message
/// ID is this and that of the prompt.
const SAVED: &str = "recovery-";
/// Kept free for the reports on a prompt, which may not be refused because
/// somebody filled the queue.
const RESERVED_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub text: String,
    /// Attachments and other content blocks.
    pub content: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// The actor takes a session without prompts. The import replaces this.
    Begin {
        identity: Identity,
        status: Status,
        /// What the Hub has. Without it a first choice would drop the others.
        settings: Settings,
    },
    Decide {
        rule: Rule,
        /// A prompt can leave now, as the Controller sees it.
        open: bool,
        /// The stored conversation cannot be read now.
        unread: bool,
        context: Context,
        /// What the item gets, if the command brings a text.
        text: Option<Text>,
        /// The ID that the client gave to this command.
        request: Option<String>,
        /// The Controller made this message ID, and makes it again when the
        /// owner asks for the same prompt again.
        again: bool,
    },
    /// The session comes from the Hub, or goes back to it.
    Move(Box<import::Move>),
    /// A prompt of the superagent. It leaves now, or the actor refuses it.
    Supervise {
        cmid: String,
        text: Text,
        open: bool,
        unread: bool,
        context: Context,
        /// See [`Hub::superagent_pair_ready`].
        pair: bool,
        supervision: DispatchContext,
    },
    /// Show the readers of the Hub again what is committed. Whoever does not
    /// know whether a command got through asks for this.
    Show,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Done {
        events: Vec<Event>,
        /// The prompt that leaves with this command.
        sent: Option<u64>,
    },
    /// The client gave this command before; nothing was done now.
    Repeated { waiting: bool },
}

/// The rules said no. Nothing was written, and the same command can be given
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused(pub Refusal);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the session refused: {:?}", self.0)
    }
}

impl std::error::Error for Refused {}

/// What the rows say before a command.
pub struct Known {
    /// None while the Hub decides about this session.
    generation: Option<u64>,
    messages: Vec<String>,
    /// The request was taken before, and whether it waits.
    request: Option<bool>,
    /// Of every item, if the command asks for them.
    texts: shown::Texts,
    /// For [`Rule::CameBack`], see [`rows::ended`].
    ended: bool,
    /// Of the work that [`Rule::Lease`] is about.
    lease: LeaseState,
    /// For [`Rule::Transfer`].
    transfer: transfers::Known,
}

pub struct SessionActor {
    cas: LocalCas,
    hub: Option<Hub>,
    /// A timer whose time is before this found no process.
    started_ms: i64,
}

impl SessionActor {
    #[must_use]
    pub fn new(cas: LocalCas) -> Self {
        Self {
            cas,
            hub: None,
            started_ms: chrono::Utc::now().timestamp_millis(),
        }
    }

    /// Show the readers of the Hub what the actors commit.
    #[must_use]
    pub fn shown_in(self, hub: Hub) -> Self {
        let hub = Some(hub);
        Self { hub, ..self }
    }

    fn supervise(
        &self,
        id: &str,
        now_ms: i64,
        state: Option<Value>,
        command: Command,
        known: Known,
    ) -> Result<Decision<Value, Reply>> {
        let Command::Supervise {
            cmid,
            text,
            open,
            unread,
            context,
            pair,
            supervision,
        } = command
        else {
            bail!("another command")
        };
        ensure!(supervision.target() == id, "a prompt for another session");
        let turn = Turn {
            actor: self,
            id,
            generation: known.generation.context("the Hub has this session")?,
            now_ms,
            before: load(state)?,
            supervision: Some(supervision),
        };
        let new = New {
            id: cmid.clone(),
            cmid: Some(cmid.clone()),
            kind: Kind::Supervised,
            text: Given::Given,
        };
        let by = Origin::controller("superagent");
        let input = Input {
            facts: Facts {
                open,
                unread,
                context,
                known: known.messages,
            },
            command: Rule::Supervise { new, by, pair },
        };
        turn.decide(input, Some(text), Some(cmid), None)
    }

    fn begin(
        &self,
        id: &str,
        identity: Identity,
        status: Status,
        settings: Settings,
    ) -> Result<Decision<Value, Reply>> {
        let mut state = State::new(identity, status);
        state.settings = settings;
        let after = self.show(id, None, &state, shown::Texts::new(), Vec::new());
        let state = snapshot::encode::<Session>(&state)?;
        let mut decision = Decision::change(serde_json::from_slice(&state)?, done());
        decision.after = after;
        let id = id.to_owned();
        decision.rows = Some(Box::new(move |home, _| {
            home.core::<SessionTables, _>(|tx| rows::take(tx, &id))
        }));
        Ok(decision)
    }

    /// After the commit, and before the actor's next turn.
    /// `texts` are those that the command brought.
    fn show(
        &self,
        id: &str,
        generation: Option<u64>,
        state: &State,
        texts: shown::Texts,
        events: Vec<Event>,
    ) -> Option<AfterCommit> {
        let view = view(id, generation, state);
        let (hub, id) = (self.hub.clone()?, id.to_owned());
        let rows = shown::rows(state, texts);
        Some(Box::new(move || {
            hub.show_actor(&id, Some(view));
            hub.show_actor_rows(&id, rows);
            hub.hear_actor(&id, &events);
        }))
    }
}

/// What the Hub's readers need of a session. A session that has just begun has
/// nothing on its way, so its generation does not matter.
pub(crate) fn view(session: &str, generation: Option<u64>, state: &State) -> ActorView {
    let way = |sent: &Sent| {
        Some(ActorWay {
            generation: generation?,
            epoch: sent.epoch,
            sought: sought(session, generation?, sent),
            origin: dispatch::left_as(&sent.item),
            stage: sent.stage,
        })
    };
    let due = |draft: &Item| {
        let shown = draft
            .schedule
            .as_ref()
            .filter(|_| !state.is_offered(&draft.id));
        shown.map(|at| at.at_ms)
    };
    let cmids = |items: &[Item]| items.iter().map(|item| item.cmid.clone()).collect();
    ActorView {
        queue: cmids(&state.queue),
        drafts: cmids(&state.drafts),
        schedules: state.drafts.iter().filter_map(due).collect(),
        paused: state.paused,
        leaving: state.flight.pending.is_some(),
        sent: (state.sent.as_ref()).and_then(|sent| sent.item.cmid.clone()),
        delivery_hold: state.delivery_hold.clone(),
        way: state.sent.as_ref().and_then(way),
        taken: state.flight.taken,
        status: Some(state.status),
        stop_asked: state.stop_asked,
        settings: state.settings.clone(),
        clear: state.clear.clone(),
    }
}

fn session(actor: &str) -> Result<&str> {
    let id = actor.strip_prefix(PREFIX).filter(|id| !id.is_empty());
    id.context("not a session")
}

impl RustActor for SessionActor {
    const COMPONENT: &'static str = "session";
    const PREFIX: &'static str = PREFIX;
    /// A snapshot of the rules, with its version.
    type State = Value;
    type Command = Command;
    type Facts = Known;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Known> {
        let id = session(call.actor)?;
        let mut known = Known {
            generation: rows::generation(db, id)?,
            messages: Vec::new(),
            request: None,
            texts: shown::Texts::new(),
            ended: false,
            lease: LeaseState::Unknown,
            transfer: transfers::Known::default(),
        };
        if let ActorInput::Command(Command::Show) = input {
            known.texts = shown::texts(db, &self.cas, id)?;
        }
        if let ActorInput::Command(Command::Supervise { cmid, .. }) = input {
            let taken = rows::command(db, id, ClientId::Message(cmid))?.is_some()
                || rows::used(db, id, cmid, Use::Ever)?;
            known.messages.extend(taken.then(|| cmid.clone()));
        }
        let ActorInput::Command(Command::Decide {
            rule,
            text,
            request,
            again,
            ..
        }) = input
        else {
            return Ok(known);
        };
        if let Some(request) = request {
            known.request = rows::command(db, id, ClientId::Request(request))?;
        }
        match rule {
            Rule::Lease { work, .. } => {
                let row = rows::lease(db, id, work.kind.name(), &work.id)?;
                let state = LeaseState::of_row(row.as_deref());
                known.lease = state.context("an unknown state of a lease")?;
            }
            Rule::AddDraft { new, .. } => {
                if let Some(cmid) = saved(new) {
                    let taken = rows::command(db, id, ClientId::Message(cmid))?.is_some()
                        || rows::used(db, id, cmid, Use::Ever)?;
                    known.messages.extend(taken.then(|| cmid.to_owned()));
                }
            }
            Rule::Submit { new, .. }
            | Rule::SubmitFirst { new, .. }
            | Rule::ReplaceTurn { new, .. } => {
                if let Some(cmid) = &new.cmid {
                    let taken = if *again {
                        rows::used(db, id, cmid, Use::Now)?
                    } else {
                        rows::command(db, id, ClientId::Message(cmid))?.is_some()
                            || rows::used(db, id, cmid, Use::Ever)?
                    };
                    known.messages.extend(taken.then(|| cmid.clone()));
                }
            }
            Rule::Steer { operation, .. } | Rule::HoldDelivery { operation } => {
                let taken = rows::command(db, id, ClientId::Message(operation))?.is_some()
                    || rows::used(db, id, operation, Use::Ever)?;
                known.messages.extend(taken.then(|| operation.clone()));
            }
            Rule::Inherited { new, .. } => {
                if let Some(cmid) = &new.cmid {
                    let taken = rows::command(db, id, ClientId::Message(cmid))?.is_some()
                        || rows::used(db, id, cmid, Use::Ever)?;
                    known.messages.extend(taken.then(|| cmid.clone()));
                }
            }
            // The draft's own ID is in the state, which is not at hand here.
            Rule::SendDraft { .. } | Rule::SendAllDrafts { .. } => {
                known.messages = rows::all_used(db, id)?;
            }
            Rule::CameBack { epoch, new, .. } => {
                if let Some(generation) = known.generation {
                    let key = PromptKey {
                        session: id,
                        generation,
                        epoch: *epoch,
                    };
                    known.ended = rows::ended(db, key)?;
                }
                if let Some(cmid) = &new.cmid {
                    let again = rows::used(db, id, cmid, Use::Now)?;
                    known.messages.extend(again.then(|| cmid.clone()));
                }
            }
            Rule::Transfer { transfer, ask, .. } => {
                let cas = &self.cas;
                known.transfer = transfers::Known::read(db, cas, id, (transfer, ask), text)?;
            }
            _ => {}
        }
        Ok(known)
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Value>,
        input: ActorInput<Command>,
        known: Known,
    ) -> Result<Decision<Value, Reply>> {
        let id = session(call.actor)?;
        if let ActorInput::Command(_) = &input {
            // The ledger tells operations apart by user, not by actor.
            let own = call.op_id.strip_prefix("session/");
            let own = own.and_then(|rest| rest.strip_prefix(id));
            ensure!(
                own.is_some_and(|rest| rest.starts_with('/')),
                "the operation belongs to another session"
            );
        }
        match input {
            ActorInput::Command(Command::Begin {
                identity,
                status,
                settings,
            }) => self.begin(id, identity, status, settings),
            ActorInput::Command(Command::Move(step)) => {
                self.moves(id, call.now_ms, state, *step, &known)
            }
            ActorInput::Command(command @ Command::Supervise { .. }) => {
                self.supervise(id, call.now_ms, state, command, known)
            }
            ActorInput::Command(Command::Show) => {
                let generation = known.generation.context("the Hub has this session")?;
                let mut decision = Decision::keep(done());
                decision.after =
                    self.show(id, Some(generation), &load(state)?, known.texts, Vec::new());
                Ok(decision)
            }
            ActorInput::Command(Command::Decide {
                mut rule,
                open,
                unread,
                context,
                text,
                request,
                again,
            }) => {
                if let Some(waiting) = known.request {
                    return Ok(Decision::keep(Reply::Repeated { waiting }));
                }
                if let Rule::SendNow { command, .. } = &rule {
                    ensure!(*command == request, "two request IDs for one command");
                }
                let turn = Turn {
                    actor: self,
                    supervision: None,
                    id,
                    generation: known.generation.context("the Hub has this session")?,
                    now_ms: call.now_ms,
                    before: load(state)?,
                };
                turn.may_be(&rule)?;
                // The row says it, and not the caller.
                if let Rule::Lease { stored, .. } = &mut rule {
                    *stored = known.lease;
                }
                let old = matches!(rule, Rule::CameBack { .. }) && !known.ended;
                ensure!(!old, Refused(Refusal::NotCurrent));
                let rule = known.transfer.tell(rule)?;
                if let Some(cmid) = turn.kept(&rule, &known.messages) {
                    let events = vec![Event::Duplicate { cmid }];
                    return Ok(Decision::keep(Reply::Done { events, sent: None }));
                }
                let message = claimed(&rule, again);
                let input = Input {
                    facts: Facts {
                        open,
                        unread,
                        context,
                        known: known.messages,
                    },
                    command: rule,
                };
                turn.decide(input, text, message, request)
            }
            ActorInput::Delivered(Delivered::Wake { payload, .. }) => {
                let due = Woken::deserialize(&payload)?;
                // The session went back to the Hub, and its timers with it.
                let Some(generation) = known.generation.filter(|now| *now == due.generation())
                else {
                    return Ok(Decision::keep(done()));
                };
                let turn = Turn {
                    actor: self,
                    supervision: None,
                    id,
                    generation,
                    now_ms: call.now_ms,
                    before: load(state)?,
                };
                if let Woken::Draft(due) = &due
                    && let Some(later) = self.waits_its_turn(id, call.now_ms, due, &turn.before)?
                {
                    return Ok(later);
                }
                // A wake sees no worker. The draft goes to the queue, and the
                // Controller lets the queue go on.
                let input = Input {
                    facts: Facts {
                        open: false,
                        unread: false,
                        context: Context::Open,
                        known: Vec::new(),
                    },
                    command: due.rule(),
                };
                match turn.decide(input, None, None, None) {
                    // A refused wake is over; the draft keeps its time.
                    Err(error) if error.is::<Refused>() => Ok(Decision::keep(done())),
                    decided => decided,
                }
            }
            ActorInput::Delivered(Delivered::Effect { payload }) => {
                let ended = Ended::deserialize(&payload)?;
                // A prompt from before the session went to the Hub and back is
                // not this one, whatever its number is.
                let Some((generation, epoch)) = (known.generation)
                    .and_then(|now| Some((now, prompt_epoch(id, now, &ended.effect_id)?)))
                else {
                    return Ok(Decision::keep(done()));
                };
                let turn = Turn {
                    actor: self,
                    supervision: None,
                    id,
                    generation,
                    now_ms: call.now_ms,
                    before: load(state)?,
                };
                // Nothing leaves by this: the Controller lets the queue go on.
                let input = Input {
                    facts: Facts {
                        open: false,
                        unread: false,
                        context: Context::Open,
                        known: Vec::new(),
                    },
                    command: ended.rule(epoch),
                };
                match turn.decide(input, None, None, None) {
                    // Better evidence came first.
                    Err(error) if error.is::<Refused>() => Ok(Decision::keep(done())),
                    decided => decided,
                }
            }
            ActorInput::Delivered(_) => bail!("a session takes no messages yet"),
        }
    }
}

/// The message ID that this command uses up.
fn claimed(rule: &Rule, again: bool) -> Option<String> {
    match rule {
        Rule::Submit { new, .. }
        | Rule::SubmitFirst { new, .. }
        | Rule::ReplaceTurn { new, .. }
            if !again =>
        {
            new.cmid.clone()
        }
        // So that its record, if it is still there, is a repeat.
        Rule::Inherited { new, .. } => new.cmid.clone(),
        // It may reach the agent under this ID from here on.
        Rule::Steer { operation, .. } => Some(operation.clone()),
        // The prompt that it was saved of may still be offered.
        Rule::AddDraft { new, .. } => saved(new).map(str::to_owned),
        Rule::SendDraft { cmid, .. } => cmid.clone(),
        _ => None,
    }
}

/// The message ID of the prompt that a client saved as this draft.
fn saved(new: &New) -> Option<&str> {
    (new.cmid.as_deref()?.strip_prefix(SAVED)).filter(|cmid| !cmid.is_empty())
}

/// The message IDs under which a prompt may have left: its own, and that of the
/// attempt. A search for it must look for each of them.
#[must_use]
pub fn sought(session: &str, generation: u64, sent: &Sent) -> Vec<String> {
    let attempt = attempt_cmid(session, generation, sent.epoch);
    sent.item.cmid.iter().cloned().chain([attempt]).collect()
}

fn prompt_effect(session: &str, generation: u64, epoch: u64) -> String {
    format!("session/{session}/prompt/{generation}/{epoch}")
}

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
    /// Only a clear word counts as "not sent".
    fn rule(&self, epoch: u64) -> Rule {
        let says = |name| self.result.get(name).and_then(Value::as_bool);
        match self.outcome.as_str() {
            "applied" => Rule::Delivered { epoch },
            "not_applied" if says(dispatch::DROPPED) == Some(true) => Rule::Dropped { epoch },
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

fn operation(session: &str, op: &str) -> String {
    format!("session/{session}/{op}")
}

#[derive(Serialize, Deserialize)]
struct LeaseDue {
    work: Work,
    generation: u64,
}

/// Every payload of a wake.
#[derive(Deserialize)]
#[serde(untagged)]
enum Woken {
    Draft(timers::Due),
    Lease(LeaseDue),
}

impl Woken {
    const fn generation(&self) -> u64 {
        match self {
            Self::Draft(due) => due.generation,
            Self::Lease(due) => due.generation,
        }
    }

    fn rule(self) -> Rule {
        match self {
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

/// Give a command of the Controller to the actor of `session`. `op` follows the
/// session's prefix; the same one again does nothing new.
async fn give<B: PoolBackend, E: ActorPackExecutor>(
    host: &ActorRuntimeHost<B, E>,
    scope: &str,
    session: &str,
    op: (&str, i64),
    command: &Command,
) -> Result<Option<Reply>> {
    turn(
        host,
        scope,
        session,
        op,
        command,
        TransitionPriority::Background,
    )
    .await
}

/// The same for a client, which waits for the answer.
async fn asked<B: PoolBackend, E: ActorPackExecutor>(
    host: &ActorRuntimeHost<B, E>,
    scope: &str,
    session: &str,
    op: (&str, i64),
    command: &Command,
) -> Result<Option<Reply>> {
    turn(
        host,
        scope,
        session,
        op,
        command,
        TransitionPriority::Foreground,
    )
    .await
}

async fn turn<B: PoolBackend, E: ActorPackExecutor>(
    host: &ActorRuntimeHost<B, E>,
    scope: &str,
    session: &str,
    (op, at_ms): (&str, i64),
    command: &Command,
    priority: TransitionPriority,
) -> Result<Option<Reply>> {
    let turn = HostTurn {
        actor: &format!("{PREFIX}{session}"),
        component: Some("session"),
        delivery: None,
        owner_scope: scope,
        origin: AdmissionOrigin::LocalLoopback,
        home_epoch: host.ledger().epoch(),
        op_id: &operation(session, op),
        created_at_ms: at_ms,
        priority,
        input: serde_json::to_value(command)?,
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(reply.map(serde_json::from_value).transpose()?)
}

const fn done() -> Reply {
    Reply::Done {
        events: Vec::new(),
        sent: None,
    }
}

fn load(state: Option<Value>) -> Result<State> {
    let state = state.context("the session has no state")?;
    Ok(snapshot::decode::<Session>(&serde_json::to_vec(&state)?)?)
}

/// A change of a row, in the order in which the rules asked for it.
enum Change {
    Put {
        item: String,
        body: Body,
    },
    Drop {
        item: String,
    },
    Leaves {
        epoch: u64,
        item: String,
        cmid: Option<String>,
        origin: String,
        sender: String,
        effect_id: String,
    },
    Prompt {
        epoch: u64,
        stage: rows::Stage,
        turn: Option<String>,
    },
    Message {
        id: String,
    },
    Transfer {
        id: String,
        record: String,
        ended: bool,
    },
    Request {
        id: String,
        waiting: bool,
    },
    Lease {
        work: Work,
        state: LeaseState,
    },
}

impl Change {
    fn answered(id: String, record: &Record) -> Result<Self> {
        Ok(Self::Transfer {
            id,
            ended: record.ended,
            record: serde_json::to_string(record)?,
        })
    }
}

struct Turn<'a> {
    actor: &'a SessionActor,
    id: &'a str,
    generation: u64,
    now_ms: i64,
    before: State,
    /// Goes with the prompt that leaves in this turn.
    supervision: Option<DispatchContext>,
}

impl Turn<'_> {
    /// What the rules cannot know: the message IDs of the attempts.
    fn may_be(&self, rule: &Rule) -> Result<()> {
        let given = match rule {
            Rule::Submit { new, .. }
            | Rule::SubmitFirst { new, .. }
            | Rule::ReplaceTurn { new, .. }
            | Rule::AddDraft { new, .. }
            | Rule::ScheduleDraft { new, .. } => new.cmid.as_deref(),
            Rule::SendDraft { cmid, .. } => cmid.as_deref(),
            Rule::Transfer { ask, .. } => transfers::named(ask),
            Rule::Steer { operation, .. } | Rule::HoldDelivery { operation } => {
                Some(operation.as_str())
            }
            Rule::NoTrace { absent, .. } => {
                let Some(sent) = &self.before.sent else {
                    return Ok(());
                };
                let sought = sought(self.id, self.generation, sent);
                let all = sought.iter().all(|cmid| absent.contains(cmid));
                ensure!(all, Refused(Refusal::NotSought));
                return Ok(());
            }
            _ => None,
        };
        let plain = given.map(|cmid| cmid.strip_prefix(SAVED).unwrap_or(cmid));
        let free = !plain.is_some_and(is_attempt_cmid);
        ensure!(free, Refused(Refusal::IdInUse));
        Ok(())
    }

    /// The message ID of a saved draft whose prompt the session has or had:
    /// the client lost only the word of it.
    fn kept(&self, rule: &Rule, known: &[String]) -> Option<String> {
        let Rule::AddDraft { new, .. } = rule else {
            return None;
        };
        let prompt = saved(new)?;
        let is = |item: &Item| item.cmid.as_deref() == Some(prompt);
        let s = &self.before;
        let has = s.queue.iter().chain(&s.drafts).any(is)
            || s.sent.as_ref().is_some_and(|sent| is(&sent.item))
            || known.iter().any(|cmid| cmid == prompt);
        new.cmid.clone().filter(|_| has)
    }

    fn decide(
        self,
        input: Input,
        text: Option<Text>,
        message: Option<String>,
        request: Option<String>,
    ) -> Result<Decision<Value, Reply>> {
        let ending = match &input.command {
            Rule::Returned { .. } | Rule::Dropped { .. } => rows::Stage::Returned,
            Rule::NoTrace { .. } => rows::Stage::Parked,
            _ => rows::Stage::Ended,
        };
        let inherited = matches!(input.command, Rule::Inherited { .. });
        // One that came back late has its text with it.
        let late = match &input.command {
            Rule::CameBack { epoch, parked, .. } => Some((
                *epoch,
                if *parked {
                    rows::Stage::Parked
                } else {
                    rows::Stage::Returned
                },
            )),
            _ => None,
        };
        let requested = |state: &State| state.sent.as_ref().is_some_and(|sent| sent.requested);
        let out = Session::decide(&self.before, input, Now::from_unix_ms(self.now_ms))
            .map_err(Refused)?;
        let encoded = snapshot::encode::<Session>(&out.state)?;
        let mut changes = Vec::new();
        self.prompt_moves(&out.state, ending, &mut changes);
        let (mut effects, mut wakes, mut sent) = (Vec::new(), Vec::new(), None);
        let (mut text, mut texts) = (text, shown::Texts::new());
        for effect in out.effects {
            match effect {
                Effect::Put { id } => {
                    ensure!(
                        late.is_some()
                            || inherited
                            || encoded.len() <= snapshot::MAX_BYTES - RESERVED_BYTES,
                        "the session has too many prompts and drafts"
                    );
                    let text = text.take().context("the command has no text")?;
                    let body = Body::stage(&self.actor.cas, serde_json::to_string(&text)?)?;
                    texts.insert(id.clone(), text);
                    changes.push(Change::Put { item: id, body });
                }
                Effect::Drop { id } => changes.push(Change::Drop { item: id }),
                Effect::Send {
                    id,
                    cmid,
                    epoch,
                    origin,
                    by,
                } => {
                    ensure!(sent.replace(epoch).is_none(), "two prompts at once");
                    let effect_id = prompt_effect(self.id, self.generation, epoch);
                    effects.push(NewEffect {
                        effect_id: effect_id.clone(),
                        class: EffectClass::Unverifiable,
                        // Without the text, which is a row.
                        payload: serde_json::to_value(dispatch::Prompt {
                            kind: dispatch::KIND.to_owned(),
                            session: self.id.to_owned(),
                            generation: self.generation,
                            epoch,
                            item: id.clone(),
                            cmid: cmid.clone(),
                            requested: requested(&out.state),
                            origin: origin.clone(),
                            by: by.clone(),
                            supervision: self.supervision.clone(),
                        })?,
                    });
                    changes.push(Change::Leaves {
                        epoch,
                        item: id,
                        cmid,
                        origin: serde_json::to_string(&origin)?,
                        sender: serde_json::to_string(&by)?,
                        effect_id,
                    });
                }
                Effect::Wake { id, at_ms } => {
                    let due = timers::Due {
                        draft: id,
                        at_ms,
                        generation: self.generation,
                        late: at_ms <= self.now_ms,
                    };
                    wakes.push((at_ms, serde_json::to_value(due)?));
                }
                Effect::WakeLease { work, at_ms } => {
                    let generation = self.generation;
                    let due = LeaseDue { work, generation };
                    wakes.push((at_ms, serde_json::to_value(due)?));
                }
                Effect::Lease { work, state } => changes.push(Change::Lease { work, state }),
                Effect::Remember { transfer, record } => {
                    changes.push(Change::answered(transfer, &record)?);
                }
                Effect::CommandEnded { command } => changes.push(Change::Request {
                    id: command,
                    waiting: false,
                }),
                Effect::CommandReopened { command } => changes.push(Change::Request {
                    id: command,
                    waiting: true,
                }),
            }
        }
        let repeated = |event: &Event| matches!(event, Event::Duplicate { .. });
        let twice = out.events.iter().any(repeated);
        // Also for a repeat: this return is settled for ever.
        changes.extend(late.map(|(epoch, stage)| Change::Prompt {
            epoch,
            stage,
            turn: None,
        }));
        let message = message.filter(|_| !twice);
        changes.extend(message.map(|id| Change::Message { id }));
        changes.extend(request.map(|id| {
            Change::Request {
                waiting: (out.state.queue.iter())
                    .filter_map(|item| item.request.as_ref()?.command.as_ref())
                    .any(|command| *command == id),
                id,
            }
        }));
        let events = out
            .events
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()?;
        let after = self.actor.show(
            self.id,
            Some(self.generation),
            &out.state,
            texts,
            out.events.clone(),
        );
        let reply = Reply::Done {
            events: out.events,
            sent,
        };
        if out.state == self.before && changes.is_empty() && wakes.is_empty() {
            return Ok(Decision::keep(reply));
        }
        let mut decision = Decision::change(serde_json::from_slice(&encoded)?, reply);
        decision.events = events;
        decision.effects = effects;
        decision.wakes = wakes;
        decision.after = after;
        decision.rows = Some(self.write(changes));
        Ok(decision)
    }

    /// What this command did to the prompt that was on its way before it.
    fn prompt_moves(&self, after: &State, ending: rows::Stage, changes: &mut Vec<Change>) {
        let Some(before) = &self.before.sent else {
            return;
        };
        let now = (after.sent.as_ref()).filter(|sent| sent.epoch == before.epoch);
        let turn_of = |state: &State| {
            let current = state.flight.epoch == before.epoch;
            state.flight.turn.clone().filter(|_| current)
        };
        let (stage, turn) = match now {
            None => (ending, turn_of(&self.before)),
            Some(sent) => {
                let turn = turn_of(after);
                if sent.stage == before.stage && turn == turn_of(&self.before) {
                    return;
                }
                let stage = match sent.stage {
                    Stage::Leaving => rows::Stage::Leaving,
                    Stage::Delivered => rows::Stage::Delivered,
                    Stage::Unconfirmed => rows::Stage::Unconfirmed,
                };
                (stage, turn)
            }
        };
        changes.push(Change::Prompt {
            epoch: before.epoch,
            stage,
            turn,
        });
    }

    fn write(self, changes: Vec<Change>) -> crate::actor_runtime::CoreRows {
        let (id, generation, at_ms) = (self.id.to_owned(), self.generation, self.now_ms);
        Box::new(move |home, _| {
            home.core::<SessionTables, _>(|tx| {
                // The commit of a move could have come between.
                ensure!(
                    rows::generation(tx, &id)? == Some(generation),
                    "the session has moved"
                );
                let key = |epoch| PromptKey {
                    session: &id,
                    generation,
                    epoch,
                };
                for change in changes {
                    match change {
                        Change::Put { item, body } => rows::put_item(tx, &id, &item, body)?,
                        Change::Drop { item } => rows::drop_item(tx, &id, &item)?,
                        Change::Leaves {
                            epoch,
                            item,
                            cmid,
                            origin,
                            sender,
                            effect_id,
                        } => {
                            let prompt = rows::NewPrompt {
                                item: &item,
                                cmid: cmid.as_deref(),
                                origin: &origin,
                                sender: &sender,
                                effect_id: &effect_id,
                            };
                            rows::prompt_leaves(tx, key(epoch), &prompt, at_ms)?;
                        }
                        Change::Prompt { epoch, stage, turn } => {
                            rows::set_prompt(tx, key(epoch), stage, turn.as_deref(), at_ms)?;
                        }
                        Change::Message { id: message } => {
                            rows::set_command(tx, &id, ClientId::Message(&message), false, at_ms)?;
                        }
                        Change::Transfer {
                            id: transfer,
                            record,
                            ended,
                        } => rows::set_transfer(tx, &id, &transfer, &record, ended)?,
                        Change::Request {
                            id: request,
                            waiting,
                        } => {
                            let request = ClientId::Request(&request);
                            rows::set_command(tx, &id, request, waiting, at_ms)?;
                        }
                        Change::Lease { work, state } => {
                            let state = state.name().context("a lease without a state")?;
                            let work = (work.kind.name(), work.id.as_str());
                            rows::set_lease(tx, &id, work, state, at_ms)?;
                        }
                    }
                }
                Ok(())
            })
        })
    }
}

#[cfg(test)]
mod commands_tests;
#[cfg(test)]
mod holds_tests;
#[cfg(test)]
mod readers_tests;
