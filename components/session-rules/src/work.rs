//! What the Controller says to a session about work done for it: leases,
//! notices and the one prompt of a managed call. Only the types; the calls side
//! and the session side both build on them.
//!
//! A command changes nothing when it is repeated, but only the first one is
//! answered. [`Look`] tells the state at any time. The session keeps the state
//! of each item until the session itself is purged, so an item that it does not
//! know was never taken.
//!
//! A refusal is not stored. The same command, with the same ID, can be given
//! again and is then decided anew.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Call,
    /// A background command.
    Command,
    Subagent,
    Swarm,
    Workflow,
    Automation,
    /// The ID is the digest of the watch's key.
    Watch,
}

impl WorkKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Call => "call",
            Self::Command => "command",
            Self::Subagent => "subagent",
            Self::Swarm => "swarm",
            Self::Workflow => "workflow",
            Self::Automation => "automation",
            Self::Watch => "watch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Work {
    pub kind: WorkKind,
    pub id: String,
}

/// Both hold the session. A participant is the child of a call or the target
/// of a watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Participant,
}

/// Who the agent hears a notice from. Spelled like the origin that the prompt
/// and its echo carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSource {
    ManagedCall,
    BackgroundCommand,
    Subagent,
    Swarm,
    Workflow,
    SessionNotice,
    ApprovalNotice,
}

impl NoticeSource {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ManagedCall => "managed_call",
            Self::BackgroundCommand => "background_command",
            Self::Subagent => "subagent",
            Self::Swarm => "swarm",
            Self::Workflow => "workflow",
            Self::SessionNotice => "session_notice",
            Self::ApprovalNotice => "approval_notice",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Ask for a lease before the work is recorded anywhere.
    Lease {
        work: Work,
        role: Role,
        /// The lease ends here unless it was kept.
        deadline_ms: i64,
    },
    /// The work is recorded. It starts only after [`Answer::Kept`].
    Keep {
        work: Work,
    },
    /// The work is over, but something it started must still be cleaned up.
    Cleanup {
        work: Work,
    },
    End {
        work: Work,
    },
    /// Queue a notice for the session's agent. A session in the Trash takes it
    /// and sends it after the restore at the earliest. `notice` is also the
    /// message ID of the prompt and of its echo.
    Tell {
        notice: String,
        text: String,
        source: NoticeSource,
        /// Of the conversation that started the work. None: of the one that the
        /// session has when it takes the notice.
        clear_generation: Option<u64>,
        /// This lease ends in the same turn.
        ends: Option<Work>,
    },
    /// Take a notice back that was not sent yet. One that the session never
    /// took is remembered as withdrawn, so a later `Tell` queues nothing.
    Untell {
        notice: String,
    },
    /// The one prompt of a call to this session, which has the call's lease.
    Round {
        call: String,
        text: String,
    },
    /// Take that prompt back if it was not sent yet. One that the session never
    /// took is remembered as never started, so a later `Round` queues nothing.
    Drop {
        call: String,
    },
}

impl Command {
    /// The operation ID. It names the session, because the ledger tells IDs
    /// apart by user only, and both ends of a call have a lease for it.
    #[must_use]
    pub fn operation_id(&self, session: &str) -> String {
        let (verb, kind, id) = match self {
            Self::Lease { work, .. } => ("lease", work.kind.name(), &work.id),
            Self::Keep { work } => ("keep", work.kind.name(), &work.id),
            Self::Cleanup { work } => ("cleanup", work.kind.name(), &work.id),
            Self::End { work } => ("end", work.kind.name(), &work.id),
            Self::Tell { notice, .. } => ("tell", "notice", notice),
            Self::Untell { notice } => ("untell", "notice", notice),
            Self::Round { call, .. } => ("round", "call", call),
            Self::Drop { call } => ("drop", "call", call),
        };
        format!("session/{session}/{verb}/{kind}/{id}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Trashed,
    /// The library holds the session for an operation. Ask again later.
    Reserved,
    Deleted,
    Closing,
    /// The session has no lease for this call.
    NoLease,
    /// Too much waits there already. Ask again later.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    Granted {
        born_at_ms: i64,
        clear_generation: u64,
    },
    Kept,
    /// Also when there was no such lease.
    Ended,
    CleaningUp,
    Queued,
    /// The conversation it belongs to was cleared.
    Cleared,
    Withdrawn,
    /// It is being sent or was sent.
    Late,
    Taken,
    NeverStarted,
    Refused {
        reason: Refusal,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseState {
    Granted,
    Kept,
    /// Lets the session go to the Trash, but not be purged.
    Cleanup,
    Ended,
    /// The session never took the command.
    Unknown,
}

impl LeaseState {
    /// As a row spells it. None: there is no row.
    #[must_use]
    pub const fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Granted => "granted",
            Self::Kept => "kept",
            Self::Cleanup => "cleanup",
            Self::Ended => "ended",
            Self::Unknown => return None,
        })
    }

    /// None for a name that no state has.
    #[must_use]
    pub fn of_row(name: Option<&str>) -> Option<Self> {
        let all = [
            Self::Granted,
            Self::Kept,
            Self::Cleanup,
            Self::Ended,
            Self::Unknown,
        ];
        all.into_iter().find(|state| state.name() == name)
    }
}

/// Echo, answer, usage and the end of the turn are in the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NoticeState {
    Waiting,
    Sending,
    Sent {
        /// The turn that its prompt ran in has ended, and the transcript has
        /// that end, or its worker is gone for good. Never set by an idle
        /// moment or a timeout.
        turn_over: bool,
    },
    /// Final for sending: nobody sends it again. The transcript may still show
    /// that it arrived.
    Unconfirmed,
    /// Its conversation was cleared first.
    Dropped,
    Withdrawn,
    Unknown,
}

impl NoticeState {
    /// As a row spells it. None: there is no row.
    #[must_use]
    pub const fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Waiting => "waiting",
            Self::Sending => "sending",
            Self::Sent { turn_over: false } => "sent",
            Self::Sent { turn_over: true } => "over",
            Self::Unconfirmed => "unconfirmed",
            Self::Dropped => "dropped",
            Self::Withdrawn => "withdrawn",
            Self::Unknown => return None,
        })
    }

    /// None for a name that no state has.
    #[must_use]
    pub fn of_row(name: &str) -> Option<Self> {
        let all = [
            Self::Waiting,
            Self::Sending,
            Self::Sent { turn_over: false },
            Self::Sent { turn_over: true },
            Self::Unconfirmed,
            Self::Dropped,
            Self::Withdrawn,
        ];
        all.into_iter().find(|state| state.name() == Some(name))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RoundState {
    Waiting,
    Sending,
    /// `from_seq` is the first sequence that can belong to the prompt.
    Started {
        from_seq: u64,
    },
    /// Final for sending, as for a notice.
    Unconfirmed {
        from_seq: Option<u64>,
    },
    NeverStarted,
    Unknown,
}

/// Which items to look up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    pub leases: Vec<Work>,
    pub notices: Vec<String>,
    pub rounds: Vec<String>,
}

/// The states in the order of the question.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub leases: Vec<LeaseState>,
    pub notices: Vec<NoticeState>,
    pub rounds: Vec<RoundState>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ends_of_a_call_ask_under_their_own_id() {
        let lease = |role| Command::Lease {
            work: Work {
                kind: WorkKind::Call,
                id: "c1".into(),
            },
            role,
            deadline_ms: 1,
        };
        let parent = lease(Role::Owner).operation_id("parent");
        let child = lease(Role::Participant).operation_id("child");
        assert_eq!(parent, "session/parent/lease/call/c1");
        assert_ne!(parent, child);
    }
}
