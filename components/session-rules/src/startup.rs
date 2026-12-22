//! Tell a first launch that failed from a crash that cut off real work, and
//! decide when such a failed launch may be retired to Trash.
//!
//! The proof that no work began is monotonic within a session's lifetime:
//! nothing, not even clearing the conversation, brings it back.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// No turn has begun in this session's lifetime.
    pub unused: bool,
    /// Every event before this sequence was already proven free of work.
    pub checkpoint: Option<u64>,
    pub cleanup: Option<CleanupIntent>,
}

/// A persisted, one-shot reason to retire this exact failed launch. A notice
/// is armed before it is queued, but it authorizes the cleanup only once its
/// recipient has echoed it and completed a turn. A superseding creation or a
/// confirmed inline completion already supplies that authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupIntent {
    pub parent: String,
    pub next_seq: u64,
    pub notice_cmid: Option<String>,
    /// The owner restored the session: this failure never retires it again.
    #[serde(default)]
    pub restored: bool,
}

impl CleanupIntent {
    /// Whether this intent still authorizes the cleanup of the launch that
    /// ended before `next_seq` and belongs to `parent`.
    #[must_use]
    pub fn covers(&self, parent: Option<&str>, next_seq: u64) -> bool {
        !self.restored && self.next_seq == next_seq && parent == Some(self.parent.as_str())
    }
}

/// What one event says about work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Lifecycle(Status),
    /// A prompt, agent output, a tool call or a permission.
    Activity,
    /// Capabilities and configuration a worker reports on its own.
    Metadata,
}

/// A turn is running, or one was cut off.
#[must_use]
pub const fn turn_status(status: Status) -> bool {
    matches!(status, Status::Busy | Status::Interrupted)
}

impl Evidence {
    /// Capabilities and configuration can arrive during the handshake without
    /// a turn. Busy and Interrupted edges prove that work began even if the
    /// provider died before it echoed its prompt.
    #[must_use]
    pub const fn proves_work(self) -> bool {
        match self {
            Self::Lifecycle(status) => turn_status(status),
            Self::Activity => true,
            Self::Metadata => false,
        }
    }
}

/// Whether the events from `after` up to `next_seq` are all held and free of
/// work. A cleared transcript or a missing row is a gap and proves nothing.
fn unused_since(rows: &[(u64, Evidence)], after: u64, next_seq: u64) -> bool {
    if after > next_seq {
        return false;
    }
    let mut next = after;
    for (seq, evidence) in rows.iter().filter(|(seq, _)| *seq >= after) {
        if *seq != next || evidence.proves_work() {
            return false;
        }
        next = next.saturating_add(1);
    }
    next == next_seq
}

/// The history a restored session was loaded with.
#[derive(Debug, Clone, Copy)]
pub struct Restored<'a> {
    pub status: Status,
    pub rows: &'a [(u64, Evidence)],
    /// Whether `rows` is the whole history.
    pub complete: bool,
    pub next_seq: u64,
    pub checkpoint: Option<u64>,
}

/// Prove again that a restored session never did work. Older sessions have no
/// checkpoint; their complete loaded history suffices. An unknown older part
/// fails closed.
#[must_use]
pub fn restored_unused(history: Restored<'_>) -> bool {
    if turn_status(history.status) || history.rows.iter().any(|(_, row)| row.proves_work()) {
        return false;
    }
    (history.complete && unused_since(history.rows, 0, history.next_seq))
        || history
            .checkpoint
            .is_some_and(|through| unused_since(history.rows, through, history.next_seq))
}

/// How a session came to be, as far as it decides who may retire it.
#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    pub status: Status,
    pub parent: Option<&'a str>,
    /// Forked or continued from another conversation.
    pub inherits_history: bool,
    /// Owned by a call, a swarm, an automation or a trigger, or by the system:
    /// each of those retires its own sessions.
    pub owned_elsewhere: bool,
}

impl Launch<'_> {
    /// This session's first launch crashed before any work began.
    #[must_use]
    pub fn failed(&self, unused: bool) -> bool {
        unused
            && self.status == Status::Crashed
            && self.parent.is_some()
            && !self.inherits_history
            && !self.owned_elsewhere
    }
}

/// Who a staged or dispatched prompt came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender<'a> {
    /// Rows from before senders were recorded.
    Unrecorded,
    Session(&'a str),
    Other,
}

/// One prompt the session holds or has handed over.
#[derive(Debug, Clone, Copy)]
pub struct Prompt<'a> {
    /// It is the prompt this session was created with.
    pub creation: bool,
    pub senders: [Sender<'a>; 2],
    /// Scheduled, or sent again explicitly by its owner.
    pub customized: bool,
}

impl Prompt<'_> {
    fn untouched_delegation(&self, parent: &str) -> bool {
        self.creation
            && !self.customized
            && self.senders.iter().all(|sender| match sender {
                Sender::Unrecorded => true,
                Sender::Session(from) => *from == parent,
                Sender::Other => false,
            })
    }
}

/// Everything besides the launch itself that would be lost with the session.
#[derive(Debug, Clone, Copy)]
pub struct Holdings<'a> {
    /// Closing, trashed, or already being trashed.
    pub leaving: bool,
    /// The worker, a turn, an edit, a hold or a reservation still needs it.
    pub engaged: bool,
    pub drafts: usize,
    pub queue: &'a [Prompt<'a>],
    pub dispatched: &'a [Prompt<'a>],
}

/// Only an untouched initial delegation may be left in the queue. It stays
/// frozen in Trash like any other queue, so Restore can retry it and the
/// original watch can still report why it never ran. Even a seemingly
/// redundant edit by the owner keeps the session.
#[must_use]
pub fn may_retire(unused: bool, launch: Launch<'_>, holdings: Holdings<'_>) -> bool {
    let Some(parent) = launch.parent else {
        return false;
    };
    launch.failed(unused)
        && !holdings.leaving
        && !holdings.engaged
        && holdings.drafts == 0
        && holdings.queue.len() <= 1
        && holdings
            .queue
            .iter()
            .chain(holdings.dispatched)
            .all(|prompt| prompt.untouched_delegation(parent))
}

/// One attempt of a parent at a delegated task.
#[derive(Debug, Clone, Copy)]
pub struct Attempt<'a> {
    pub id: &'a str,
    pub parent: Option<&'a str>,
    pub owner: Option<&'a str>,
    pub task: Option<&'a str>,
    pub created_at_ms: Option<i64>,
}

impl Attempt<'_> {
    /// A later attempt of the same parent and owner at the same named task.
    /// Matching task ids under different parents are unrelated.
    #[must_use]
    pub fn supersedes(&self, earlier: &Attempt<'_>) -> bool {
        self.task.is_some_and(|task| !task.trim().is_empty())
            && earlier.task == self.task
            && earlier.id != self.id
            && self.parent.is_some()
            && earlier.parent == self.parent
            && earlier.owner == self.owner
            && earlier.created_at_ms <= self.created_at_ms
    }
}

/// Whether the retired launch's own prompt was retired with it. Trash keeps
/// the queue for inspection, but for a watch of that launch the prompt is no
/// longer pending, even if a late snapshot turns Crashed into Exited.
#[must_use]
pub fn retired_prompt(state: &State, trashed: bool, creation: bool) -> bool {
    state.unused
        && trashed
        && creation
        && state
            .cleanup
            .as_ref()
            .is_some_and(|intent| !intent.restored)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Observe {
        evidence: Evidence,
    },
    /// The launch failed: remember how far its history is proven, so a restart
    /// does not have to read it again.
    Checkpoint {
        next_seq: u64,
    },
    /// The parent learned of the failure, by notice or by trying again.
    ArmCleanup {
        parent: String,
        next_seq: u64,
        notice_cmid: Option<String>,
    },
    /// The owner restored the session. This wins over the old notice and over
    /// a superseding attempt, also when a late watch arms the failure again.
    KeepRestored {
        parent: String,
        next_seq: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    WorkBegan,
    CheckpointMoved,
    CleanupChanged,
}

pub struct Startup;

impl Rules for Startup {
    const FAMILY: &'static str = "startup";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Never> {
        let mut next = state.clone();
        let event = match command {
            Command::Observe { evidence } => {
                next.unused &= !evidence.proves_work();
                (next.unused != state.unused).then_some(Event::WorkBegan)
            }
            Command::Checkpoint { next_seq } => {
                next.checkpoint = Some(next_seq);
                (next.checkpoint != state.checkpoint).then_some(Event::CheckpointMoved)
            }
            Command::ArmCleanup {
                parent,
                next_seq,
                notice_cmid,
            } => {
                let settled = state.cleanup.as_ref().is_some_and(|prior| {
                    prior.next_seq == next_seq
                        && (prior.restored
                            || prior.notice_cmid.is_none()
                            || prior.notice_cmid == notice_cmid)
                });
                (!settled).then(|| {
                    next.cleanup = Some(CleanupIntent {
                        parent,
                        next_seq,
                        notice_cmid,
                        restored: false,
                    });
                    Event::CleanupChanged
                })
            }
            Command::KeepRestored { parent, next_seq } => {
                next.cleanup = Some(CleanupIntent {
                    parent,
                    next_seq,
                    notice_cmid: None,
                    restored: true,
                });
                Some(Event::CleanupChanged)
            }
        };
        let outcome = Outcome::new(next);
        Ok(match event {
            Some(event) => outcome.event(event),
            None => outcome,
        })
    }
}
