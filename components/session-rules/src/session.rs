//! A whole session as one state: its queue, drafts, the prompt on its way and
//! what holds them. The other families decide the single questions; this module
//! joins them, so that one command is one transition.
//!
//! The state keeps no text. An item is named by its ID, and its text is a row
//! that the caller stores in the same commit ([`Effect::Put`], [`Effect::Drop`]).

mod changing;
mod clearing;
mod configuring;
mod delivery;
mod facts;
mod holding;
mod items;
mod leases;
mod lists;
mod notices;
mod pausing;
mod sending;
mod transfers;
mod trashing;
mod wakeups;
mod wrapping;

use serde::{Deserialize, Serialize};

use super::work::{self, LeaseState, NoticeSource, NoticeState, Work};
use super::{
    Now, Outcome, Rules, Status, clear, configuration, flight, queue, request, restart, stop,
    transfer, trash,
};
pub use changing::{Back, CHANGE, Consumed, Load, Message};
pub use configuring::{Correction, Settings, corrections};
pub use facts::{Context, Facts};
pub use items::{
    CameBack, Delivery, Editor, Item, Kind, Origin, Schedule, Steered, Text, Unresolved,
};
pub use leases::{Ask as LeaseAsk, Lease, Stage as LeaseStage};
pub use notices::{Row as NoticeRow, Told};
pub use pausing::PauseReason;
pub use sending::Untouched;
pub use transfers::{Ask, HeldDraft};
pub use wakeups::{Asked, Wakeup};
pub use wrapping::Refusal as WrapUpRefusal;

/// What does not change while the session exists.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct Identity {
    /// After a failure only one prompt that nobody asked for starts the worker.
    pub counts_restarts: bool,
    /// The message ID of a fired draft is this and the draft's ID.
    pub timer_prefix: String,
    /// A managed call owns the conversation.
    pub managed: bool,
    /// An automation run owns it.
    pub automated: bool,
    #[serde(default)]
    pub born_at_ms: i64,
}

/// How far the prompt on its way has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The effect is proposed. Whether it left is not known here.
    Leaving,
    /// The worker has it.
    Delivered,
    /// It may have left and nobody confirmed it. It is never sent again by
    /// itself.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub item: Item,
    pub epoch: u64,
    pub stage: Stage,
    /// Somebody asked for it now, so a return keeps that request.
    pub requested: bool,
    /// Its sender took it back on the way. It does not return to the queue.
    #[serde(default)]
    pub cancelled: bool,
    /// Its turn ended. Before the word that it arrived, that may have been the end of
    /// an earlier one; after it, see [`State::unshown`].
    #[serde(default)]
    pub over: bool,
    /// It was shown while it was still leaving. That can have been an earlier attempt,
    /// so if this one comes back, it does not leave again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shown: bool,
}

/// What an operation wants of a session that it reserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Release {
    /// Nothing: the operation was given up.
    GiveUp,
    Trash {
        at_ms: i64,
        with: Option<String>,
    },
    Restore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct State {
    pub identity: Identity,
    pub status: Status,
    pub flight: flight::State,
    pub stop: stop::State,
    pub restart: Option<stop::Restart>,
    pub requests: request::State,
    pub paused: bool,
    /// Why only a person may resume, or send anything past the pause.
    #[serde(
        default,
        deserialize_with = "pausing::read",
        skip_serializing_if = "Option::is_none"
    )]
    pub pause_reason: Option<PauseReason>,
    pub trash: trash::State,
    /// It left the Trash, and what came due there is not settled yet. See
    /// [`Command::KeepMissed`].
    #[serde(default)]
    pub restored: bool,
    /// The operation that reserved the session.
    #[serde(default)]
    pub reserved_by: Option<String>,
    /// The Clear that empties the transcript now.
    pub clear: Option<String>,
    /// The conversation moves to another session.
    pub moving: bool,
    pub fork_staging: bool,
    /// The interrupting message that owns the next turn.
    pub delivery_hold: Option<String>,
    /// Nobody will ever know whether that message arrived. It never leaves.
    #[serde(default)]
    pub unresolved: Option<Unresolved>,
    pub queue: Vec<Item>,
    pub drafts: Vec<Item>,
    /// Scheduled drafts that came due while they were in use.
    pub deferred: Vec<String>,
    /// Items being steered into the running turn. They stay as they are until
    /// it is known whether the agent has them.
    #[serde(default)]
    pub steered: Vec<Steered>,
    /// Drafts whose move from or to another owner has not ended.
    #[serde(default)]
    pub held_drafts: Vec<HeldDraft>,
    #[serde(default)]
    pub settings: Settings,
    pub editing: Option<Editor>,
    pub editing_epoch: u64,
    pub sent: Option<Sent>,
    #[serde(default)]
    pub came_back: Option<CameBack>,
    /// Recovery drafts that nobody has changed. See [`Command::Shown`].
    #[serde(default)]
    pub untouched: Vec<Untouched>,
    /// Notices in the queue with a lasting refusal, since another prompt left or came
    /// back after them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub still_refused: Vec<CameBack>,
    /// How the session came to be interrupted, while it is.
    #[serde(default)]
    pub interrupted: Option<restart::Interruption>,
    /// Somebody asked to stop the turn, and its end is not reported yet.
    #[serde(default)]
    pub stop_asked: bool,
    /// Open leases only.
    #[serde(default)]
    pub leases: Vec<Lease>,
    /// Notices that may still change.
    #[serde(default)]
    pub notices: Vec<Told>,
    /// Counts the Clears. A notice of an earlier conversation is not sent.
    #[serde(default)]
    pub clear_generation: u64,
    /// The wakeup that the agent asked for.
    #[serde(default)]
    pub wakeup: Option<Wakeup>,
    /// The last request for one that was heard. A worker repeats what nobody
    /// acknowledged, also after the wakeup is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// The wakeups since the owner's last turn. See [`super::schedule::unattended`].
    #[serde(default)]
    pub unattended: u32,
    /// The session that supervises this one. Always empty for now.
    pub supervisor: Option<String>,
}

impl State {
    /// What the Hub, which keeps the Trash, says of the session now. The state may
    /// be older, so a restore that nobody told it of is seen here.
    pub fn in_trash(&mut self, now: trash::State) {
        self.restored |= self.trash.trashed.is_some() && now.trashed.is_none();
        self.trash = now;
    }

    #[must_use]
    pub fn new(identity: Identity, status: Status) -> Self {
        Self {
            identity,
            status,
            flight: flight::State::default(),
            stop: stop::State::default(),
            restart: None,
            requests: request::State::default(),
            paused: false,
            pause_reason: None,
            trash: trash::State::default(),
            restored: false,
            reserved_by: None,
            clear: None,
            moving: false,
            fork_staging: false,
            delivery_hold: None,
            unresolved: None,
            queue: Vec::new(),
            drafts: Vec::new(),
            deferred: Vec::new(),
            steered: Vec::new(),
            held_drafts: Vec::new(),
            settings: Settings::default(),
            editing: None,
            editing_epoch: 0,
            sent: None,
            came_back: None,
            untouched: Vec::new(),
            still_refused: Vec::new(),
            interrupted: None,
            stop_asked: false,
            leases: Vec::new(),
            notices: Vec::new(),
            clear_generation: 0,
            wakeup: None,
            asked: None,
            unattended: 0,
            supervisor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub facts: Facts,
    pub command: Command,
}

/// A new prompt or draft. `id` names the item from now on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct New {
    pub id: String,
    pub cmid: Option<String>,
    pub kind: Kind,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Submit {
        new: New,
        /// Who wrote it; a wakeup has an author of its own.
        origin: Option<Origin>,
        by: Origin,
        front: bool,
        /// Given by the call or run that owns the conversation.
        managed: bool,
    },
    /// Put a new prompt first, whatever waits. It may leave through a pause.
    SubmitFirst {
        new: New,
        origin: Option<Origin>,
        by: Origin,
        /// Send it at once if no turn runs. The caller stops one that does.
        now: bool,
    },
    EditQueued {
        id: String,
        text: Text,
        by: Origin,
    },
    RemoveQueued {
        id: String,
    },
    /// A client takes back what it sent under this message ID.
    CancelQueued {
        cmid: String,
    },
    ClearQueue,
    ReorderQueue {
        order: Vec<String>,
    },
    SendNow {
        id: String,
        by: Origin,
        /// The client's command, which it may repeat.
        command: Option<String>,
    },
    QueuedToDraft {
        id: String,
        by: Origin,
    },
    AddDraft {
        new: New,
        by: Origin,
    },
    EditDraft {
        id: String,
        text: Text,
        by: Origin,
    },
    RemoveDraft {
        id: String,
    },
    ClearDrafts,
    ReorderDrafts {
        order: Vec<String>,
    },
    /// Schedule the draft with this ID or message ID, or a new one.
    ScheduleDraft {
        id: Option<String>,
        new: New,
        at_ms: i64,
        delivery: Delivery,
        by: Origin,
    },
    UnscheduleDraft {
        id: String,
    },
    DraftDue {
        id: String,
        /// The time its timer was armed for.
        at_ms: Option<i64>,
    },
    SendDraft {
        id: String,
        cmid: Option<String>,
        front: bool,
        by: Origin,
    },
    SendAllDrafts {
        by: Origin,
    },
    /// Put a message of the owner first, so that the agent may be asked to come
    /// to an end. Unlike [`Command::SendNow`] it respects a pause.
    WrapUp {
        /// A queued prompt or a draft.
        id: String,
        /// The message ID that the prompt of a draft gets.
        cmid: Option<String>,
        by: Origin,
        /// See [`Editor::token`].
        token: Option<String>,
    },
    Edit {
        id: Option<String>,
        token: Option<String>,
    },
    /// The client that edited is gone.
    AbandonEdit {
        id: String,
        epoch: u64,
    },
    Pause {
        on: bool,
    },
    /// A person lets the queue go on, whatever paused it. See
    /// [`State::pause_reason`].
    PersonResumes,
    /// The Hub and the ledger disagreed about this session, and a person left it
    /// to its actor. What the actor knows may be old, so nothing of it leaves
    /// before a person resumes.
    AfterHold,
    /// Nothing else leaves until the message of this operation, which ends the
    /// running turn, did. The operation is its message ID.
    HoldDelivery {
        operation: String,
    },
    /// The turn goes on, or a person decided so.
    ReleaseDelivery {
        operation: String,
        /// Only a person ends the hold of a message whose end nobody knows.
        #[serde(default)]
        by_person: bool,
    },
    /// The turn is over: the message that ended it takes the next one.
    ReplaceTurn {
        new: New,
        by: Origin,
    },
    /// Hold an item for the operation that steers it into the running turn.
    /// Without an item, a message of its own joins the turn.
    Steer {
        id: Option<String>,
        operation: String,
    },
    /// The operation ended. The agent has the text, or certainly not.
    Steered {
        operation: String,
        delivered: bool,
    },
    /// The other owner of a draft asks, under the ID of the transfer.
    Transfer {
        transfer: String,
        ask: Ask,
        /// What the session answered before.
        #[serde(default)]
        known: transfer::State,
    },
    /// Hide the draft while another session is asked to take it.
    OfferDraft {
        id: String,
        transfer: String,
        to: String,
    },
    /// It took the draft, or certainly never will.
    OfferEnded {
        transfer: String,
        moved: bool,
    },
    /// Hold everything that waits for the session that takes over.
    HandOver {
        /// Begins with [`CHANGE`] and is never used for a second attempt.
        change: String,
        /// Somebody takes an earlier change back.
        back: Option<Back>,
    },
    /// Take what the other session held.
    TakeOver {
        change: String,
        load: Box<Load>,
        /// What the session answered before.
        #[serde(default)]
        known: transfer::State,
    },
    /// The other session took it, or certainly never will.
    HandedOver {
        change: String,
        moved: bool,
    },
    Rename {
        title: String,
        /// Only if this is still the title.
        #[serde(default)]
        only: Option<String>,
    },
    /// Somebody chose an option of the agent.
    Configure {
        selection: configuration::Selection,
        /// What the Controller remembers about the choice, beside the options.
        #[serde(default)]
        marks: serde_json::Map<String, serde_json::Value>,
        /// The worker starts again for it, so no turn may run.
        needs_idle: bool,
    },
    /// The agent no longer offers what was chosen.
    Corrected {
        corrections: Vec<Correction>,
    },
    /// Hold every prompt until the transcript is empty.
    Clear {
        operation: String,
    },
    /// It is empty and the worker is replaced, or the Clear failed.
    ClearOver {
        operation: String,
    },
    /// Something the head may have waited for has changed. Only for this row,
    /// if one is named.
    Drain {
        by: queue::Drain,
        #[serde(default)]
        row: Option<String>,
        revive: bool,
    },
    /// The worker has the prompt.
    Delivered {
        epoch: u64,
        /// The first row of the transcript that can belong to its turn.
        #[serde(default)]
        from_seq: Option<u64>,
    },
    /// The prompt certainly did not reach the agent.
    Returned {
        epoch: u64,
        /// A request to send it now holds, if the reason `passes`.
        keeps_request: bool,
        /// See [`CameBack::passes`].
        #[serde(default)]
        passes: bool,
        /// See [`CameBack::reason`].
        #[serde(default)]
        reason: Option<String>,
    },
    /// The prompt certainly did not reach the agent, and there is nothing to
    /// send again.
    Dropped {
        epoch: u64,
        /// Its message ID may not be used any more. Its text becomes a draft that
        /// only a person sends. Otherwise it had nothing to say.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retired: bool,
    },
    /// Nobody knows whether the prompt left.
    Unconfirmed {
        epoch: u64,
    },
    /// The Machine reported everything it has, and no trace of an unconfirmed
    /// prompt, or of one that it accepted.
    NoTrace {
        epoch: u64,
        /// The message IDs under which nothing was found.
        absent: Vec<String>,
        /// Those that were certainly its own when it left.
        own: Vec<String>,
    },
    /// The prompt of `epoch` never reached the agent, but its turn seemed over
    /// and the item is gone. The caller has its text and has checked that it
    /// did not come back before.
    CameBack {
        epoch: u64,
        new: New,
        origin: Option<Origin>,
        by: Option<Origin>,
        /// Nobody can tell whether the agent has it: only a person sends it.
        parked: bool,
        /// What the row of this notice says.
        #[serde(default)]
        stored: Option<NoticeRow>,
    },
    /// A prompt that the Hub sent before the actor had the session, and that
    /// came back or left no trace. It becomes a draft that only a person sends.
    Inherited {
        new: New,
        origin: Option<Origin>,
        /// See [`Untouched::sought`].
        #[serde(default)]
        sought: bool,
    },
    /// The agent shows the prompt that left under this message ID, or the item with
    /// this ID, as one of `origin` if that is still known. Its text goes, and its
    /// recovery draft unless somebody changed it or holds it. While the prompt still
    /// leaves this only says that it arrived, so it is said again after that. This
    /// attempt may leave only while its stage is [`Stage::Leaving`]; one that did not
    /// is reported as [`Command::Dropped`].
    ///
    /// Whatever waits in the queue does not leave by itself after this. The rules do
    /// not store which items left before, so this may only be said of a message that
    /// was sent: whoever reports it needs the record of that dispatch.
    Shown {
        cmid: String,
        origin: Option<Origin>,
    },
    TurnStarted {
        turn: String,
    },
    TurnEnded {
        turn: Option<String>,
        /// The agent finished it. It did not fail, and nobody cut it off.
        #[serde(default)]
        normal: bool,
    },
    StatusChanged {
        to: Status,
        reason: stop::Reason,
        /// The Controller or the Machine restarted under an open turn.
        #[serde(default)]
        by_restart: bool,
    },
    /// Somebody asks to stop the work. Given before the worker is told.
    AskStop {
        by: Origin,
    },
    /// A person retries: the count of automatic starts begins again.
    LiftHold,
    /// A person resumes the queue, so an earlier stop is over.
    StopOver,
    WorkerIdle {
        epoch: u64,
    },
    /// What the worker says about its turn, without a start or an end.
    TurnObserved {
        turn: Option<String>,
    },
    /// The turn of this prompt is over, as the Controller saw it. That can be
    /// heard before [`Self::Delivered`]. None: the work that the worker already
    /// had ([`Self::WorkerHoldsPrompt`]).
    Over {
        epoch: Option<u64>,
    },
    /// The worker has a prompt that the session did not send in this process.
    WorkerHoldsPrompt,
    /// The worker starts again with new credentials. Only the status changes:
    /// an earlier failure and a stop stay on record.
    Reloading,
    /// Send this now, or never: a prompt of the superagent waits in no queue
    /// and starts no worker.
    Supervise {
        new: New,
        by: Origin,
        /// The other session of the pair takes part, and neither is one that
        /// must be left alone.
        pair: bool,
    },
    /// An operation of the library wants to move the session. It takes no new
    /// work from here on.
    Reserve {
        operation: String,
        /// The Controller works on it in a way that the session does not know.
        changing: bool,
        orchestrated: bool,
        system: bool,
        background: bool,
    },
    Release {
        operation: String,
        to: Release,
    },
    /// Work asks for a lease, or says what becomes of it.
    Lease {
        work: Work,
        ask: LeaseAsk,
        /// What the row of this work says.
        stored: LeaseState,
    },
    /// Tell the agent this notice, which is the message ID as well. The session
    /// tells a repeat by the row.
    Tell {
        notice: String,
        source: NoticeSource,
        /// None: of the conversation as it is now.
        clear_generation: Option<u64>,
        /// This lease ends in the same turn. With what its row says.
        ends: Option<(Work, LeaseState)>,
        /// See [`NoticeRow::reports`].
        reports: bool,
        stored: Option<NoticeRow>,
    },
    /// Take the notice back. The session remembers it, also for one that it
    /// does not know yet.
    Untell {
        notice: String,
        reports: bool,
        stored: Option<NoticeRow>,
    },
    /// The one prompt of a call to this session. It is kept like a notice, under
    /// its message ID.
    Round {
        call: String,
        cmid: String,
        stored: Option<NoticeRow>,
    },
    /// Take that prompt back.
    Drop {
        cmid: String,
        stored: Option<NoticeRow>,
    },
    /// The conversation was cleared this many times.
    Cleared {
        generation: u64,
    },
    /// The agent asks to be woken. The text comes with it.
    ArmWakeup {
        id: String,
        at_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked: Option<Asked>,
    },
    /// `cmid` is the message ID that its prompt gets.
    WakeupDue {
        id: String,
        at_ms: i64,
        cmid: String,
    },
    /// The same for an agent that wakes itself: the wakeup ends without a prompt.
    RetireWakeup {
        id: String,
        at_ms: i64,
    },
    /// The owner took part in the running turn, without a prompt of its own.
    HumanTurn,
    /// A timer came due in the Trash, or the session was just restored. What is
    /// due by now is not sent any more.
    KeepMissed,
    /// The session is being deleted, or that was given up.
    Close {
        on: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Accepted before; nothing is sent again.
    Duplicate { cmid: String },
    /// The owner began a turn.
    OwnerTurn,
    /// A completion notice left the queue unsent, by somebody's choice.
    NoticeSettled { cmid: String },
    /// The first prompt that waits after a second failure: tell the owner.
    AutomaticPromptsWait,
    /// Too late to take this prompt back for certain. If it turns out that the
    /// agent never got it, it is dropped.
    CancelNoted { cmid: String },
    /// The prompt was taken back and will not run.
    Cancelled { cmid: String },
    /// The cancelled prompt may have reached the agent.
    CancelUncertain { cmid: String },
    /// An unconfirmed prompt became a draft.
    Parked { id: String },
    /// Scheduled drafts came due in the Trash. They are ordinary drafts now.
    TimersMissed,
    /// A wakeup ended unsent, because its agent wakes itself.
    WakeupRetired,
    /// Prompts that no person sent were in the queue of a restored session. They are
    /// ordinary drafts now.
    AutomaticKept,
    /// The answer to a `Tell` or an `Untell`. Its state is that of `row`.
    NoticeAnswered {
        notice: String,
        answer: work::Answer,
        revision: u64,
    },
    /// A notice that the session took has changed.
    NoticeChanged {
        notice: String,
        state: NoticeState,
        revision: u64,
        reports: bool,
    },
    /// The answer about a lease, also when nothing changed.
    Lease { work: Work, state: LeaseState },
    /// What the session says about a transfer, now and for ever.
    TransferAnswered {
        transfer: String,
        record: transfer::Record,
    },
    /// Whoever holds an item for editing gives it back with this number.
    Editing { epoch: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    /// Store the text that came with the command under this item.
    Put {
        id: String,
    },
    /// The item is gone, and its text with it.
    Drop {
        id: String,
    },
    /// Send the item's text once. At most one for each command.
    Send {
        id: String,
        cmid: Option<String>,
        epoch: u64,
        origin: Option<Origin>,
        by: Origin,
    },
    /// Wake the session at this time for the draft. A later schedule or none
    /// makes the wake stale, so nothing has to be cancelled.
    Wake {
        id: String,
        at_ms: i64,
    },
    /// Wake the session at this time for its wakeup. A later one makes this
    /// wake stale.
    WakeUp {
        at_ms: i64,
    },
    /// Store the new state of this lease. The row stays until the session is
    /// purged.
    Lease {
        work: Work,
        state: LeaseState,
    },
    /// Store what the session knows of this notice. The row stays until the
    /// session is purged.
    Notice {
        notice: String,
        row: NoticeRow,
    },
    /// Wake the session at this time: the lease ends then, unless it was kept.
    WakeLease {
        work: Work,
        at_ms: i64,
    },
    /// Remember that a held command ended, or that it waits again.
    CommandEnded {
        command: String,
    },
    CommandReopened {
        command: String,
    },
    /// Store what the session answered to this transfer.
    Remember {
        transfer: String,
        record: transfer::Record,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Trashed,
    /// A call or an automation run owns the conversation.
    Controlled,
    /// There is no such item, or it is gone.
    Missing,
    /// The message ID belongs to another prompt.
    IdInUse,
    /// It is being steered into the running turn.
    Steered,
    /// The draft is on its way from or to another owner.
    Held,
    /// The prompt may have reached the agent already.
    TooLate,
    /// A late report about another prompt or turn.
    NotCurrent,
    /// After a failure a program starts the session once, and only a person after
    /// that.
    StartsFail,
    /// Automatic prompts wait until the owner of the session lets them go on.
    PromptsHeld,
    /// Prompts may already have been sent, so only a person goes on.
    NeedsPerson,
    /// The prompt is still on its way.
    NotUnconfirmed,
    /// The prompt may have left under a message ID that nobody looked for.
    NotSought,
    /// One of the two sessions is busy, paused or has something waiting.
    NotIdle,
    Clear(clear::Refusal),
    /// The option cannot get this value.
    Setting(configuration::Refusal),
    /// More than a session keeps of its title and options.
    TooLong,
    WrapUp(wrapping::Refusal),
    /// It cannot go into the Trash, or out of it, now.
    Stays(trash::Refusal),
    Work(work::Refusal),
}

/// A command while it is decided.
struct Turn<'a> {
    s: State,
    facts: &'a Facts,
    now: Now,
    events: Vec<Event>,
    effects: Vec<Effect>,
    /// What became of notices that have left the lists.
    left: notices::Left,
}

pub struct Session;

impl Rules for Session {
    const FAMILY: &'static str = "session";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Input;
    type Event = Event;
    type Effect = Effect;
    type Refusal = Refusal;

    fn decide(
        state: &State,
        Input { facts, command }: Input,
        now: Now,
    ) -> Result<Outcome<State, Event, Effect>, Refusal> {
        let mut turn = Turn {
            s: state.clone(),
            facts: &facts,
            now,
            events: Vec::new(),
            effects: Vec::new(),
            left: notices::Left::default(),
        };
        turn.settle_unseen_restore(&command);
        turn.run(command)?;
        turn.drop_unwanted();
        turn.settle_requests();
        turn.settle_wait();
        turn.settle_notices(state);
        Ok(Outcome {
            state: turn.s,
            events: turn.events,
            effects: turn.effects,
        })
    }
}

impl Turn<'_> {
    /// What became of a prompt that left before.
    fn learns(&mut self, command: Command) {
        match command {
            Command::Inherited {
                new,
                origin,
                sought,
            } => self.inherited(new, origin, sought),
            Command::Shown { cmid, origin } => self.shown(&cmid, origin.as_ref()),
            _ => {}
        }
    }

    fn stops(&mut self, command: Command) {
        match command {
            Command::AskStop { by } => self.ask_stop(&by),
            Command::LiftHold => self.lift_hold(),
            Command::StopOver => self.s.stop_asked = false,
            _ => {}
        }
    }

    fn run(&mut self, command: Command) -> Result<(), Refusal> {
        match command {
            Command::Submit {
                new,
                origin,
                by,
                front,
                managed,
            } => self.submit(new, origin, by, front, managed),
            Command::SubmitFirst {
                new,
                origin,
                by,
                now,
            } => self.submit_first(new, origin, by, now),
            Command::EditQueued { id, text, by } => self.edit_queued(&id, text, by),
            Command::RemoveQueued { id } => self.remove_queued(&id),
            Command::CancelQueued { cmid } => self.cancel_queued(&cmid),
            Command::ClearQueue => self.clear_queue(),
            Command::ReorderQueue { order } => self.reorder_queue(&order),
            Command::SendNow { id, by, command } => self.send_now(&id, by, command),
            Command::QueuedToDraft { id, by } => self.queued_to_draft(&id, by),
            Command::AddDraft { new, by } => self.add_draft(new, by),
            Command::EditDraft { id, text, by } => self.edit_draft(&id, text, by),
            Command::RemoveDraft { id } => self.remove_draft(&id),
            Command::ClearDrafts => self.clear_drafts(),
            Command::ReorderDrafts { order } => self.reorder_drafts(&order),
            Command::ScheduleDraft {
                id,
                new,
                at_ms,
                delivery,
                by,
            } => self.schedule_draft(id.as_deref(), new, at_ms, delivery, by),
            Command::UnscheduleDraft { id } => self.unschedule_draft(&id),
            Command::DraftDue { id, at_ms } => self.draft_due(&id, at_ms),
            Command::SendDraft {
                id,
                cmid,
                front,
                by,
            } => self.send_draft(&id, cmid, front, by),
            Command::SendAllDrafts { by } => self.send_all_drafts(&by),
            command @ Command::WrapUp { .. } => self.wraps_up(command),
            Command::Edit { id, token } => self.edit(id, token),
            Command::AbandonEdit { id, epoch } => self.abandon_edit(&id, epoch),
            Command::Pause { on } => self.pause(on),
            Command::PersonResumes => {
                self.resume();
                Ok(())
            }
            Command::AfterHold => {
                self.after_hold();
                Ok(())
            }
            command @ (Command::Clear { .. } | Command::ClearOver { .. }) => self.clears(command),
            command @ (Command::Rename { .. }
            | Command::Configure { .. }
            | Command::Corrected { .. }) => self.sets(command),
            command @ (Command::HoldDelivery { .. }
            | Command::ReleaseDelivery { .. }
            | Command::ReplaceTurn { .. }
            | Command::Steer { .. }
            | Command::Steered { .. }) => self.joins_the_turn(command),
            command @ (Command::Transfer { .. }
            | Command::OfferDraft { .. }
            | Command::OfferEnded { .. }) => self.draft_moves(command),
            command @ (Command::HandOver { .. }
            | Command::TakeOver { .. }
            | Command::HandedOver { .. }) => self.changes_hands(command),
            Command::Drain { by, row, revive } => {
                self.drain(by, revive, row.as_deref(), None, None);
                Ok(())
            }
            Command::Delivered { epoch, from_seq } => {
                self.left.from_seq = from_seq;
                self.delivered(epoch)
            }
            Command::Returned {
                epoch,
                keeps_request,
                passes,
                reason,
            } => self.returned(epoch, keeps_request, passes, reason),
            Command::Dropped { epoch, retired } if retired => self.retired(epoch),
            Command::Dropped { epoch, .. } => self.had_nothing(epoch),
            Command::Unconfirmed { epoch } => self.unconfirmed(epoch),
            Command::NoTrace { epoch, absent, own } => self.no_trace(epoch, &absent, own),
            Command::CameBack {
                epoch,
                new,
                origin,
                by,
                parked,
                stored,
            } => {
                let notice = new.cmid.clone().filter(|_| new.kind == Kind::Notice);
                self.came_back(epoch, new, origin, by, parked)?;
                self.reopen(notice, stored);
                Ok(())
            }
            command @ (Command::Inherited { .. } | Command::Shown { .. }) => {
                self.learns(command);
                Ok(())
            }
            Command::TurnStarted { turn } => self.turn_started(turn),
            Command::TurnEnded { turn, normal } => self.turn_ended(turn, normal),
            Command::StatusChanged {
                to,
                reason,
                by_restart,
            } => {
                self.status_changed(to, reason, by_restart);
                Ok(())
            }
            command @ (Command::AskStop { .. } | Command::LiftHold | Command::StopOver) => {
                self.stops(command);
                Ok(())
            }
            Command::WorkerIdle { epoch } => self.worker_idle(epoch),
            Command::TurnObserved { turn } => {
                self.turn_observed(turn);
                Ok(())
            }
            Command::Over { epoch } => self.over(epoch),
            Command::WorkerHoldsPrompt => {
                self.worker_holds_prompt();
                Ok(())
            }
            Command::Reloading => {
                self.s.status = Status::Starting;
                Ok(())
            }
            Command::Supervise { new, by, pair } => self.supervise(new, by, pair),
            Command::KeepMissed => self.library(Command::KeepMissed),
            command @ (Command::Reserve { .. } | Command::Release { .. }) => self.library(command),
            Command::Lease { work, ask, stored } => self.lease(work, ask, stored),
            command @ (Command::Tell { .. }
            | Command::Untell { .. }
            | Command::Round { .. }
            | Command::Drop { .. }
            | Command::Cleared { .. }) => self.notices(command),
            command @ (Command::ArmWakeup { .. }
            | Command::WakeupDue { .. }
            | Command::RetireWakeup { .. }
            | Command::HumanTurn) => self.wakes_up(command),
            Command::Close { on } => self.close(on),
        }
    }
}
