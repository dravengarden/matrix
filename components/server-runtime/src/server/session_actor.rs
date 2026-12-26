//! The `session:<id>` actor (Stage 7 of `chg-n24pzc-hub-sunset`). It connects
//! the rules of a session to the ledger: its state, its rows and the effect
//! that sends a prompt, and hears from that effect what became of it. Nothing
//! outside tests adds it, or the handler in `dispatch`, to a Home yet.
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use tokio::sync::mpsc::UnboundedSender;

use crate::actor_ledger::{
    Connection, EffectClass, LocalCas, PromptPayer, Source, TransitionPriority, prompts_held,
};
use crate::actor_runtime::{
    ActorCall, ActorInput, ActorPackExecutor, ActorRuntimeHost, AfterCommit, Decision, NewEffect,
    RustActor, Turn as HostTurn,
};
use crate::agent_model::NoticeKind;
use crate::core::{
    ActorView, ActorWay, Hub, MANAGED_CALL_CMID_PREFIX, attempt_cmid, attempt_parts,
    is_attempt_cmid,
};
use crate::home_admission::AdmissionOrigin;
use crate::matrix_session_rules::{
    Now, Rules as _, Status,
    session::{
        Command as Rule, Context, Effect, Event, Facts, Identity, Input, Item, Kind, New,
        NoticeRow, Origin, Refusal, Sent, Session, Settings, Stage, State, Text as Given,
    },
    snapshot,
    transfer::Record,
    work::{Answer, Command as ToSession, LeaseState, Refusal as NoWork, Work},
};
use crate::server::{delivery_checks::ChangedNotice, delivery_trial::Route};
use crate::session_rows::{self as rows, Body, ClientId, PromptKey, SessionTables, Use};
use crate::superagent::DispatchContext;

mod changing;
pub mod commands;
pub mod deleting;
mod desk;
pub mod dispatch;
pub mod entry;
pub mod evidence;
pub mod import;
mod inbox;
pub mod moving;
pub mod queue;
pub mod reports;
pub mod returning;
pub mod service;
mod shown;
mod timers;
pub mod transfers;
pub mod widgets;

use entry::Entry;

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
    /// The session takes over what waited in another one.
    Change(Box<changing::Brought>),
    /// The session comes from the Hub, or goes back to it.
    Move(Box<import::Move>),
    /// After the global widget move, in this session’s own commit.
    Widget(Box<widgets::Write>),
    /// What work done for the session wants of it.
    Work {
        command: ToSession,
        open: bool,
        unread: bool,
        context: Context,
    },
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
    /// To [`Command::Work`]. None: the session took it before.
    Worked { answer: Option<Answer> },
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
    widget_at: Option<i64>,
    /// The request was taken before, and whether it waits.
    request: Option<bool>,
    /// Of every item, if the command asks for them.
    texts: shown::Texts,
    /// See [`Facts::prompts_held`].
    prompts_held: bool,
    /// A change of the agent brings prompts that are held where they come from.
    brings_hold: bool,
    /// For [`Rule::CameBack`], see [`rows::ended`].
    ended: bool,
    /// The same: the transcript shows it, so it was used after all.
    shown: bool,
    /// The item that left under the message ID of [`Rule::Shown`], if that names an
    /// attempt.
    left: Option<String>,
    work: inbox::Rows,
    /// For [`Rule::Transfer`].
    transfer: transfers::Known,
}

pub struct SessionActor {
    cas: LocalCas,
    hub: Option<Hub>,
    /// A timer whose time is before this found no process.
    started_ms: i64,
    entry: Option<Entry>,
    /// Hears of every notice that a commit changed.
    changes: Option<UnboundedSender<ChangedNotice>>,
}

impl SessionActor {
    #[must_use]
    pub fn new(cas: LocalCas) -> Self {
        Self {
            cas,
            hub: None,
            started_ms: chrono::Utc::now().timestamp_millis(),
            entry: None,
            changes: None,
        }
    }

    /// New work comes in only where this lets it.
    #[must_use]
    pub fn guarded_by(self, entry: Entry) -> Self {
        let entry = Some(entry);
        Self { entry, ..self }
    }

    /// Say after each commit which notices it changed. Only the rows count: a word can
    /// be lost.
    #[must_use]
    pub fn tell_changes_to(self, changes: UnboundedSender<ChangedNotice>) -> Self {
        let changes = Some(changes);
        Self { changes, ..self }
    }

    fn may_enter(&self, id: &str, route: Option<Route<'_>>) -> Result<()> {
        let (Some(entry), Some(route)) = (&self.entry, route) else {
            return Ok(());
        };
        entry(id, route).map_err(anyhow::Error::new)
    }

    /// Show the readers of the Hub what the actors commit.
    #[must_use]
    pub fn shown_in(self, hub: Hub) -> Self {
        let hub = Some(hub);
        Self { hub, ..self }
    }

    /// Who pays for the automatic prompts of this session.
    fn payer(&self, id: &str) -> PromptPayer {
        let account = self.hub.as_ref().and_then(|hub| hub.session_account(id));
        PromptPayer::new(format!("{PREFIX}{id}"), account)
    }

    /// The main Store must say that the session has moved. Until then a restart
    /// that cannot read the ledger may give it back to the Hub. What another
    /// actor sends is committed there already, and is not refused.
    fn may_act(&self, id: &str) -> Result<()> {
        let Some(hub) = &self.hub else {
            return Ok(());
        };
        hub.actor_may_act(id).map_err(anyhow::Error::msg)
    }

    /// The state as this turn finds it. The Hub knows whether the session is in the
    /// Trash or on its way there, and an older answer in the state never counts.
    fn before(&self, id: &str, state: Option<Value>) -> Result<State> {
        let mut state = load(state)?;
        if let Some(trash) = self.hub.as_ref().and_then(|hub| hub.trash_facts(id)) {
            state.in_trash(trash);
        }
        Ok(state)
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
            before: self.before(id, state)?,
            supervision: Some(supervision),
            asked: None,
            by_message: false,
            unstarted: false,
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
                prompts_held: known.prompts_held,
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
            hub.repeat_echo(&id);
        }))
    }

    /// Tell whoever follows the notices, after the readers of the Hub.
    fn after(
        &self,
        id: &str,
        generation: u64,
        shown: Option<AfterCommit>,
        changed: Vec<(String, u64)>,
    ) -> Option<AfterCommit> {
        let Some(changes) = self.changes.clone().filter(|_| !changed.is_empty()) else {
            return shown;
        };
        let session = id.to_owned();
        Some(Box::new(move || {
            if let Some(shown) = shown {
                shown();
            }
            for (notice, revision) in changed {
                let _ = changes.send(ChangedNotice {
                    session: session.clone(),
                    generation,
                    notice,
                    revision,
                });
            }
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
            item: sent.item.id.clone(),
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
        scheduled: (state.drafts.iter())
            .filter(|draft| draft.schedule.is_some())
            .filter_map(|draft| draft.cmid.clone())
            .collect(),
        paused: state.is_paused(),
        needs_person: state.pause_reason.is_some(),
        leaving: state.flight.pending.is_some(),
        sent: (state.sent.as_ref()).and_then(|sent| sent.item.cmid.clone()),
        delivery_hold: state.delivery_hold.clone(),
        way: state.sent.as_ref().and_then(way),
        taken: state.flight.taken,
        status: Some(state.status),
        stop_asked: state.stop_asked,
        settings: state.settings.clone(),
        clear: state.clear.clone(),
        wakeup: state.wakeup.as_ref().map(|held| held.at_ms),
        untouched: (state.untouched.iter())
            .flat_map(|draft| draft.left_as.iter().cloned())
            .collect(),
        sought: (state.untouched.iter())
            .filter(|draft| draft.sought)
            .flat_map(|draft| draft.left_as.iter().cloned())
            .collect(),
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
        if let ActorInput::Command(
            Command::Decide { .. }
            | Command::Widget(_)
            | Command::Work { .. }
            | Command::Supervise { .. }
            | Command::Change(_),
        ) = input
        {
            self.may_act(id)?;
        }
        let mut known = Known {
            generation: rows::generation(db, id)?,
            prompts_held: prompts_held(db, &self.payer(id))?,
            brings_hold: false,
            messages: Vec::new(),
            widget_at: None,
            request: None,
            texts: shown::Texts::new(),
            ended: false,
            shown: false,
            left: None,
            work: inbox::Rows::default(),
            transfer: transfers::Known::default(),
        };
        if let ActorInput::Command(Command::Widget(write)) = input {
            write.check(db)?;
            // Clear advances the generation without reading any of the old documents.
            if !matches!(write.action, widgets::Action::Clear) {
                crate::store::session_widgets::home::check_documents(db, &self.cas, id)?;
            }
            if let widgets::Action::Deliver { cmid, .. } = &write.action {
                // Submit and a saved recovery draft claim the same original ID.
                let taken = rows::command(db, id, ClientId::Message(cmid))?.is_some()
                    || rows::used(db, id, cmid, Use::Ever)?;
                known.messages.extend(taken.then(|| cmid.clone()));
                let record = crate::store::session_widgets::home::interaction(db, id, cmid)?
                    .context("missing widget click")?;
                known.widget_at = Some(record.created_at_ms);
            }
        }
        if let ActorInput::Command(Command::Show) = input {
            known.texts = shown::texts(db, &self.cas, id)?;
        }
        if let ActorInput::Command(Command::Change(brought)) = input {
            brought.look(db, id, &mut known, |from| self.payer(from))?;
        }
        if let ActorInput::Command(Command::Supervise { cmid, .. }) = input {
            let taken = rows::command(db, id, ClientId::Message(cmid))?.is_some()
                || rows::used(db, id, cmid, Use::Ever)?;
            known.messages.extend(taken.then(|| cmid.clone()));
        }
        if let Some(cmid) = inbox::wakes_as(id, input) {
            let taken = rows::command(db, id, ClientId::Message(&cmid))?.is_some()
                || rows::used(db, id, &cmid, Use::Ever)?;
            known.messages.extend(taken.then_some(cmid));
        }
        if let Some(command) = inbox::asked(input)? {
            known.work = inbox::Rows::read(db, id, &command)?;
            if let Some(notice) = &inbox::told(&command) {
                let taken = rows::command(db, id, ClientId::Message(notice))?.is_some()
                    || rows::used(db, id, notice, Use::Ever)?;
                known.messages.extend(taken.then(|| notice.clone()));
            }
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
            Rule::SendDraft { .. } | Rule::SendAllDrafts { .. } | Rule::WrapUp { .. } => {
                known.messages = rows::all_used(db, id)?;
            }
            Rule::Shown { cmid, .. } => {
                if let Some((session, generation, epoch)) = attempt_parts(cmid)
                    && session == id
                    && known.generation == Some(generation)
                {
                    let key = PromptKey {
                        session,
                        generation,
                        epoch,
                    };
                    known.left = rows::item_of(db, key)?;
                }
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
                let echoed = |cmid: &String| {
                    let hub = self.hub.as_ref();
                    hub.is_some_and(|hub| hub.is_cmid_already_echoed(id, cmid))
                };
                known.shown = echoed(&new.id) || new.cmid.as_ref().is_some_and(echoed);
                if let Some(cmid) = &new.cmid {
                    let again = rows::used(db, id, cmid, Use::Now)?;
                    known.messages.extend(again.then(|| cmid.clone()));
                    known.work.notice = inbox::notice(db, id, cmid)?;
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
            ActorInput::Command(Command::Widget(write)) => self.widget(call, state, *write, known),
            ActorInput::Command(Command::Begin {
                identity,
                status,
                settings,
            }) => self.begin(id, identity, status, settings),
            ActorInput::Command(Command::Move(step)) => {
                self.moves(id, call.now_ms, state, *step, &known)
            }
            ActorInput::Command(command @ Command::Supervise { .. }) => {
                self.may_enter(id, Some(Route::Other("supervise")))?;
                self.supervise(id, call.now_ms, state, command, known)
            }
            ActorInput::Command(Command::Change(brought)) => {
                self.may_enter(id, Some(Route::Other("change the agent")))?;
                self.takes_over(id, call.now_ms, state, *brought, known)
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
                    asked: None,
                    by_message: false,
                    unstarted: false,
                    id,
                    generation: known.generation.context("the Hub has this session")?,
                    now_ms: call.now_ms,
                    before: self.before(id, state)?,
                };
                turn.may_be(&rule)?;
                turn.completes(&mut rule, known.work.notice, again)?;
                let old = matches!(rule, Rule::CameBack { .. }) && !known.ended;
                ensure!(!old, Refused(Refusal::NotCurrent));
                if let Rule::CameBack { new, .. } = &rule
                    && known.shown
                {
                    let cmid = new.cmid.clone().unwrap_or_else(|| new.id.clone());
                    let events = vec![Event::Duplicate { cmid }];
                    return Ok(Decision::keep(Reply::Done { events, sent: None }));
                }
                // The answer to a repeat is that of before.
                let repeated = |cmid: String| known.messages.contains(&cmid);
                if !claimed(&rule, again).is_some_and(repeated) {
                    self.may_enter(id, entry::of_rule(&rule, text.as_ref(), again))?;
                }
                let mut rule = known.transfer.tell(rule)?;
                turn.names_its_item(&mut rule, known.left);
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
                        prompts_held: known.prompts_held,
                    },
                    command: rule,
                };
                turn.decide(input, text, message, request)
            }
            ActorInput::Command(Command::Work {
                command,
                open,
                unread,
                context,
            }) => {
                let turn = Turn {
                    actor: self,
                    supervision: None,
                    asked: Some(command.clone()),
                    by_message: false,
                    unstarted: false,
                    id,
                    generation: known.generation.context("the Hub has this session")?,
                    now_ms: call.now_ms,
                    before: self.before(id, state)?,
                };
                if !known.work.is_known(&command) {
                    self.may_enter(id, entry::of_work(&command))?;
                }
                let (rule, text) = known.work.rule(command, false);
                let input = Input {
                    facts: Facts {
                        open,
                        unread,
                        context,
                        known: known.messages,
                        prompts_held: known.prompts_held,
                    },
                    command: rule,
                };
                turn.decide(input, text, None, None)
            }
            ActorInput::Delivered(delivered) => {
                self.delivered(id, call.now_ms, state, delivered, known)
            }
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
        Rule::SendDraft { cmid, .. } | Rule::WrapUp { cmid, .. } => cmid.clone(),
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

fn operation(session: &str, op: &str) -> String {
    format!("session/{session}/{op}")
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

/// Who asks. What names nobody counts as the host's.
pub(super) fn source(command: &Command) -> Source {
    let Command::Decide { rule, .. } = command else {
        return Source::Host;
    };
    match rule {
        Rule::Submit { by, .. }
        | Rule::SubmitFirst { by, .. }
        | Rule::EditQueued { by, .. }
        | Rule::SendNow { by, .. }
        | Rule::QueuedToDraft { by, .. }
        | Rule::AddDraft { by, .. }
        | Rule::EditDraft { by, .. }
        | Rule::ScheduleDraft { by, .. }
        | Rule::SendDraft { by, .. }
        | Rule::SendAllDrafts { by }
        | Rule::WrapUp { by, .. }
        | Rule::ReplaceTurn { by, .. } => match by {
            Origin::Owner => Source::Person,
            Origin::Peer { .. } => Source::Agent,
            Origin::Automation | Origin::Controller { .. } => Source::Host,
        },
        _ => Source::Host,
    }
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
        source: source(command),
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

/// Project a committed envelope and, only for the open session, its texts.
/// The caller pins the read transaction across the whole list.
pub(super) fn read_projection(
    db: &Connection,
    cas: &LocalCas,
    id: &str,
    generation: u64,
    mut envelope: Value,
    open: bool,
) -> Result<(ActorView, Option<crate::core::ActorRows>)> {
    let state = load(envelope.get_mut("state").map(Value::take))?;
    let rows = if open {
        Some(shown::rows(&state, shown::texts(db, cas, id)?))
    } else {
        None
    };
    Ok((view(id, Some(generation), &state), rows))
}

pub(super) fn load(state: Option<Value>) -> Result<State> {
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
        /// Who pays, unless it is a person's.
        payer: Option<PromptPayer>,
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
        /// Whoever paid gets the point back.
        free: bool,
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
    Notice {
        notice: String,
        row: NoticeRow,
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
    /// What work wants of the session in this turn, and whether an actor asks,
    /// which hears by message.
    asked: Option<ToSession>,
    by_message: bool,
    /// The prompt that comes back started no worker either.
    unstarted: bool,
}

impl Turn<'_> {
    /// What the rules cannot know: the message IDs of the attempts.
    fn may_be(&self, rule: &Rule) -> Result<()> {
        if let Rule::SendDraft { id, by, .. } = rule
            && id.starts_with(widgets::HELD)
        {
            ensure!(by.is_owner(), Refused(Refusal::Controlled));
        }
        // Only the Controller names a message as a notice, or as that of a call.
        let own_words = match rule {
            Rule::Submit { managed: true, .. } => false,
            Rule::Submit { new, .. }
            | Rule::SubmitFirst { new, .. }
            | Rule::AddDraft { new, .. }
            | Rule::ScheduleDraft { new, .. } => new.kind == Kind::Prompt,
            Rule::SendDraft { .. } => true,
            _ => false,
        };
        let given = match rule {
            Rule::Submit { new, .. }
            | Rule::SubmitFirst { new, .. }
            | Rule::ReplaceTurn { new, .. }
            | Rule::AddDraft { new, .. }
            | Rule::ScheduleDraft { new, .. } => new.cmid.as_deref(),
            Rule::SendDraft { cmid, .. } | Rule::WrapUp { cmid, .. } => cmid.as_deref(),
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
        let reserved = |cmid: &str| {
            NoticeKind::from_cmid(cmid).is_some() || cmid.starts_with(MANAGED_CALL_CMID_PREFIX)
        };
        let notice = |cmid| own_words && reserved(cmid);
        let free = !plain.is_some_and(|cmid| is_attempt_cmid(cmid) || notice(cmid));
        ensure!(free, Refused(Refusal::IdInUse));
        Ok(())
    }

    /// What the caller cannot say of its rule.
    fn completes(&self, rule: &mut Rule, row: Option<NoticeRow>, again: bool) -> Result<()> {
        match rule {
            // The row says it, and not the caller.
            Rule::CameBack { stored, .. } => *stored = row,
            // A program's retry after the one automatic start is another start,
            // whatever the last prompt was.
            Rule::SubmitFirst { new, by, .. }
                if again && !by.is_owner() && self.before.restart.is_some() =>
            {
                new.kind = Kind::Timer;
            }
            Rule::Lease { .. }
            | Rule::Tell { .. }
            | Rule::Untell { .. }
            | Rule::Round { .. }
            | Rule::Drop { .. } => bail!("work is asked for in its own words"),
            _ => {}
        }
        Ok(())
    }

    /// An echo under the ID of an attempt is that of the item that `left` with it.
    fn names_its_item(&self, rule: &mut Rule, left: Option<String>) {
        if let Rule::Shown { cmid, origin } = rule
            && let Some(item) = left
            // A draft knows what it left under.
            && self.before.drafts.iter().all(|draft| draft.id != item)
        {
            (*cmid, *origin) = (item, None);
        }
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

    /// The wake of a scheduled draft.
    fn wake(&self, draft: String, at_ms: i64) -> Result<Value> {
        Ok(serde_json::to_value(timers::Due {
            draft,
            at_ms,
            generation: self.generation,
            late: at_ms <= self.now_ms,
        })?)
    }

    /// The wake of the wakeup that the agent asked for.
    fn wakeup(&self, state: &State, at_ms: i64) -> Result<Value> {
        let held = state.wakeup.as_ref().context("no wakeup is held")?;
        Ok(serde_json::to_value(timers::WakeupDue {
            wakeup: held.id.clone(),
            at_ms,
            generation: self.generation,
            late: at_ms <= self.now_ms,
        })?)
    }

    fn decide(
        self,
        input: Input,
        mut text: Option<Text>,
        message: Option<String>,
        request: Option<String>,
    ) -> Result<Decision<Value, Reply>> {
        self.decide_with(input, |_| text.take(), message, request)
    }

    /// `text` has that of each item which the command brings.
    fn decide_with(
        self,
        input: Input,
        mut text: impl FnMut(&str) -> Option<Text>,
        message: Option<String>,
        request: Option<String>,
    ) -> Result<Decision<Value, Reply>> {
        let ending = match &input.command {
            Rule::Returned { .. } | Rule::Dropped { .. } => rows::Stage::Returned,
            Rule::NoTrace { .. } => rows::Stage::Parked,
            _ => rows::Stage::Ended,
        };
        let inherited = matches!(input.command, Rule::Inherited { .. });
        let arms = matches!(input.command, Rule::ArmWakeup { .. });
        let woken = match &input.command {
            Rule::WakeupDue { cmid, .. } => Some(cmid.clone()),
            _ => None,
        };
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
        let mut texts = shown::Texts::new();
        for effect in out.effects {
            match effect {
                Effect::Put { id } => {
                    let fits = encoded.len() <= snapshot::MAX_BYTES - RESERVED_BYTES;
                    let full = Refused(Refusal::Work(NoWork::Full));
                    ensure!(fits || (self.asked.is_none() && !arms), full);
                    ensure!(
                        fits || late.is_some() || inherited,
                        "the session has too many prompts and drafts"
                    );
                    let text = text(&id).context("the command has no text")?;
                    let body = Body::stage(&self.actor.cas, serde_json::to_string(&text)?)?;
                    texts.insert(id.clone(), text);
                    changes.push(Change::Put { item: id, body });
                }
                Effect::Drop { id } => changes.push(Change::Drop { item: id }),
                Effect::Send { epoch, .. } => {
                    ensure!(sent.replace(epoch).is_none(), "two prompts at once");
                    let (effect, row) = self.leaves(effect, requested(&out.state))?;
                    effects.push(effect);
                    changes.push(row);
                }
                Effect::Wake { id, at_ms } => wakes.push((at_ms, self.wake(id, at_ms)?)),
                Effect::WakeUp { at_ms } => wakes.push((at_ms, self.wakeup(&out.state, at_ms)?)),
                Effect::Notice { notice, row } => changes.push(Change::Notice { notice, row }),
                Effect::WakeLease { work, at_ms } => {
                    let generation = self.generation;
                    let due = inbox::LeaseDue { work, generation };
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
            free: false,
        }));
        // It is taken only once the wakeup is a prompt.
        let became = |cmid: &String| {
            let is = |item: &Item| item.cmid.as_ref() == Some(cmid);
            out.state.queue.iter().any(is)
                || out.state.sent.as_ref().is_some_and(|sent| is(&sent.item))
        };
        let message = message.or(woken.filter(became)).filter(|_| !twice);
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
        let told = changes.iter().filter_map(|change| match change {
            Change::Notice { notice, row } => Some((notice.clone(), row.revision)),
            _ => None,
        });
        let after = (self.actor).after(self.id, self.generation, after, told.collect());
        let messages = self.reports(&out.events)?;
        let reply = match &self.asked {
            Some(asked) => Reply::Worked {
                answer: inbox::answer(asked, &out.events, &out.state),
            },
            None => Reply::Done {
                events: out.events,
                sent,
            },
        };
        if out.state == self.before && changes.is_empty() && wakes.is_empty() {
            let mut decision = Decision::keep(reply);
            decision.messages = messages;
            return Ok(decision);
        }
        let mut decision = Decision::change(serde_json::from_slice(&encoded)?, reply);
        decision.events = events;
        decision.effects = effects;
        decision.wakes = wakes;
        decision.messages = messages;
        decision.after = after;
        decision.rows = Some(self.write(changes));
        Ok(decision)
    }

    /// A prompt that leaves: the effect that sends it, and its row.
    fn leaves(&self, effect: Effect, requested: bool) -> Result<(NewEffect, Change)> {
        let Effect::Send {
            id,
            cmid,
            epoch,
            origin,
            by,
        } = effect
        else {
            bail!("no prompt")
        };
        let effect_id = prompt_effect(self.id, self.generation, epoch);
        let persons = [origin.as_ref(), Some(&by)].map(|it| it.is_some_and(Origin::is_owner));
        let row = Change::Leaves {
            payer: (persons != [true; 2]).then(|| self.actor.payer(self.id)),
            epoch,
            item: id.clone(),
            cmid: cmid.clone(),
            origin: serde_json::to_string(&origin)?,
            sender: serde_json::to_string(&by)?,
            effect_id: effect_id.clone(),
        };
        let effect = NewEffect {
            effect_id,
            class: EffectClass::Unverifiable,
            // Without the text, which is a row.
            payload: serde_json::to_value(dispatch::Prompt {
                kind: dispatch::KIND.to_owned(),
                session: self.id.to_owned(),
                generation: self.generation,
                epoch,
                item: id,
                cmid,
                requested,
                origin,
                by,
                supervision: self.supervision.clone(),
            })?,
        };
        Ok((effect, row))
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
            free: self.unstarted && stage == rows::Stage::Returned,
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
                            payer,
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
                            if let Some(payer) = payer {
                                tx.pay_prompt(&effect_id, &payer)?;
                            }
                        }
                        Change::Prompt {
                            epoch,
                            stage,
                            turn,
                            free,
                        } => {
                            rows::set_prompt(tx, key(epoch), stage, turn.as_deref(), at_ms)?;
                            let open = [rows::Stage::Leaving, rows::Stage::Unconfirmed];
                            if !open.contains(&stage) {
                                let effect = prompt_effect(&id, generation, epoch);
                                tx.prompt_ended(&effect, free)?;
                            }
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
                        Change::Notice { notice, row } => {
                            inbox::set_notice(tx, &id, &notice, row, at_ms)?;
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
