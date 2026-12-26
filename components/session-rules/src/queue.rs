//! Which prompt a session may send now, and on whose behalf.
//!
//! The rows and their text stay with the caller; these rules see only the
//! facts that hold a prompt back. A session sends one prompt per turn, from
//! the head of its queue. What may send it differs: an automatic drain only
//! into an idle live worker, a request of the owner also into a stopped one
//! and past a Pause.

use serde::{Deserialize, Serialize};

use super::Status;

/// What stands between a session and its next prompt, whichever it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct Gate {
    pub status: Status,
    /// No prompt is on its way or running.
    pub free: bool,
    /// In Trash, or on its way there.
    pub trashed: bool,
    /// An interrupting prompt owns the next turn.
    pub delivery_hold: bool,
    pub clearing: bool,
    /// The conversation moves to another session.
    pub moving: bool,
    /// The native copy of a fork is not ready.
    pub fork_staging: bool,
    /// The stored conversation cannot be read now.
    pub unread: bool,
}

impl Gate {
    /// Whether the session can take a prompt. Only a request that may
    /// `revive` starts a stopped worker again: an automatic one would send the
    /// next prompt into an agent that just lost an unfinished task.
    #[must_use]
    pub const fn ready(self, revive: bool) -> bool {
        (matches!(self.status, Status::Running) || (revive && self.status.stopped()))
            && self.free
            && !self.trashed
            && !self.delivery_hold
            && !self.changing()
    }

    /// Whether an operation that owns the conversation is still running: a
    /// Clear, a move to another session, or the staging of a fork. One that
    /// nobody can read waits in the same way until it is back.
    #[must_use]
    pub const fn changing(self) -> bool {
        self.clearing || self.moving || self.fork_staging || self.unread
    }
}

/// What an open editor protects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Editing {
    Nothing,
    /// A scheduled draft holds only its own timer.
    Draft,
    /// The head row itself.
    Head,
    /// Another queued row, or one that is gone.
    Row,
}

/// Who drains the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Drain {
    /// A turn ended or the queue changed.
    Automatic,
    /// The worker or the Machine of the session came back.
    WorkerBack,
    /// Maintenance tries a refused notice again, once its wait is over, and counts it.
    SlowRetry,
    /// Maintenance found what the head waited for.
    Retry,
    /// Somebody asks for it now.
    Requested,
    /// Maintenance repeats an earlier request that had to wait.
    RepeatedRequest,
}

impl Drain {
    /// Whether it passes Pause and an open editor.
    #[must_use]
    pub const fn requested(self) -> bool {
        matches!(self, Self::Requested | Self::RepeatedRequest)
    }

    /// Whether nobody asked for it and nobody checked what the head waits for.
    #[must_use]
    pub const fn automatic(self) -> bool {
        matches!(self, Self::Automatic | Self::WorkerBack | Self::SlowRetry)
    }
}

/// Why the head stays queued, or that it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Dispatch,
    Trashed,
    NotReady,
    Paused,
    Empty,
    ContextHold,
    Editing,
    /// Only the retry that checked the head's resource may send it.
    AwaitsRetry,
    /// The request being repeated was for another row.
    NotRequested,
    /// The row is being withdrawn or steered into the running turn.
    Reserved,
}

/// The queue as a drain finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct Queue {
    pub paused: bool,
    /// Prompts may already have been sent, and it is no person who asks now: the
    /// pause holds a request as well.
    #[serde(default)]
    pub held: bool,
    pub empty: bool,
    pub editing: Editing,
    /// The session waits for its execution Machine.
    pub awaits_target: bool,
    /// The head is a request that had to wait.
    pub head_requested: bool,
}

/// Whether the head may leave. The two questions about other state are asked
/// only when nothing cheaper already holds the queue: whether the context lets
/// this prompt in, and whether the row is being withdrawn or steered.
pub fn drain(
    gate: Gate,
    queue: Queue,
    by: Drain,
    revive: bool,
    context_allows: impl FnOnce() -> bool,
    reserved: impl FnOnce() -> bool,
) -> Decision {
    if gate.trashed {
        return Decision::Trashed;
    }
    if !gate.ready(revive) {
        return Decision::NotReady;
    }
    if queue.held || queue.paused && !by.requested() {
        return Decision::Paused;
    }
    if queue.empty {
        return Decision::Empty;
    }
    if !context_allows() {
        return Decision::ContextHold;
    }
    // Editing a queued row holds the whole queue against automatic drains:
    // the owner is rewriting this one or something behind it.
    if !by.requested() && matches!(queue.editing, Editing::Head | Editing::Row) {
        return Decision::Editing;
    }
    // Any other automatic drain would take the head out only for the
    // dispatcher to refuse it and queue it again under a new row id, which a
    // terminal editing that row reads as a sent message.
    if by.automatic() && (queue.awaits_target || queue.head_requested) {
        return Decision::AwaitsRetry;
    }
    if by == Drain::RepeatedRequest {
        // Another terminal may have sent, removed or reordered the row since.
        if !queue.head_requested {
            return Decision::NotRequested;
        }
        // The repeat resumes once the edit is saved or abandoned.
        if queue.editing == Editing::Head {
            return Decision::Editing;
        }
    }
    if reserved() {
        return Decision::Reserved;
    }
    Decision::Dispatch
}

/// Where a new prompt goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// Straight to the worker; it is never listed as queued.
    Direct,
    Front,
    Back,
}

/// How a new prompt was handed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    /// A dispatcher takes prompts.
    pub wired: bool,
    /// Goes ahead of what is queued.
    pub front: bool,
    /// Sent past a Pause that is not [`Queue::held`].
    pub forced: bool,
}

/// Place a new prompt. It overtakes nothing: with anything queued it queues.
/// Any direct prompt may start a stopped worker again.
pub fn place(
    gate: Gate,
    queue: Queue,
    admission: Admission,
    context_allows: impl FnOnce() -> bool,
) -> Placement {
    let direct = admission.wired
        && !queue.held
        && (admission.forced || !queue.paused)
        && gate.ready(true)
        && queue.empty
        && context_allows();
    match (direct, admission.front) {
        (true, _) => Placement::Direct,
        (false, true) => Placement::Front,
        (false, false) => Placement::Back,
    }
}

/// Where a returned prompt goes: first, but behind a request that was promised
/// the head meanwhile.
#[must_use]
pub fn return_position(head_requested: bool) -> usize {
    usize::from(head_requested)
}

/// What a completion notice does to a stopped worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wake {
    Now,
    /// Only a Clear, a move or a fork in progress is in the way. The notice
    /// asks again when that ends.
    Later,
    No,
}

/// Whether a completion notice at the head may wake a cleanly stopped worker.
pub fn wakes_for_notice(
    gate: Gate,
    queue: Queue,
    closing: bool,
    leads: impl FnOnce() -> bool,
) -> Wake {
    let wakes = gate.status == Status::Exited
        && gate.free
        && !gate.trashed
        && !gate.delivery_hold
        && !closing
        && !queue.paused
        && queue.editing == Editing::Nothing
        && !queue.awaits_target
        && !queue.head_requested
        && leads();
    match (wakes, gate.changing()) {
        (true, false) => Wake::Now,
        (true, true) => Wake::Later,
        (false, _) => Wake::No,
    }
}

/// Whether the prompt that interrupted a turn may take the next one. `owns`
/// tells that the delivery hold is its own.
pub fn interrupts(gate: Gate, owns: bool, context_allows: impl FnOnce() -> bool) -> bool {
    let unheld = Gate {
        delivery_hold: false,
        ..gate
    };
    owns && unheld.ready(false) && context_allows()
}

/// A change somebody makes to a queued row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
    Remove,
    /// A client cancels the request it made under this message id.
    Cancel,
    /// The owner withdraws a prompt by its message id.
    Withdraw,
    Rewrite,
    ClearAll,
    Promote,
    /// Promote, and keep it first until its resource is back.
    Hold,
    MoveToDrafts,
    Reorder,
}

/// What a change must leave alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Respects {
    /// A Trash that is being committed.
    pub trash: bool,
    /// A handoff that is being cancelled and will restore the queue.
    pub returning: bool,
    /// A row being steered into the running turn.
    pub steered: bool,
}

impl Edit {
    /// The table differs per change for no recorded reason. It is kept as the
    /// Controller always had it; the README lists the doubtful entries.
    #[must_use]
    pub const fn respects(self) -> Respects {
        let (trash, returning, steered) = match self {
            Self::Remove | Self::Reorder => (true, true, false),
            Self::Cancel => (false, true, true),
            Self::Rewrite | Self::ClearAll => (true, true, true),
            Self::Promote | Self::MoveToDrafts => (true, false, true),
            Self::Hold | Self::Withdraw => (false, false, true),
        };
        Respects {
            trash,
            returning,
            steered,
        }
    }
}

/// Whether a restart must not send a stored row again: the worker may have
/// received it. It becomes a draft, which only a person can send. A prompt
/// with a delivery ledger of its own is settled there.
#[must_use]
pub const fn uncertain(handed_over: bool, own_ledger: bool) -> bool {
    handed_over && !own_ledger
}
