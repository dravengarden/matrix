//! What the transcript record stores, and the seam to its storage.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::position::{Consumed, Position, Skipped};
use super::projection::ProjectionState;
use crate::agent_model::{Event, Status};
use crate::persistence::blocks::OpenKind;
use crate::store::runtime_incidents::RowIncident;
use crate::transcript_anchors::SnapshotMark;

/// One row of a commit.
#[derive(Debug, Clone, PartialEq)]
pub struct RowWrite {
    pub seq: u64,
    /// The whole persisted event, or `None` when only `open` changed.
    pub payload: Option<serde_json::Value>,
    pub open: Option<OpenKind>,
    pub anchor_key: Option<String>,
    /// The latest worker events joined into the row.
    pub consumed: Option<Consumed>,
}

/// A fact that the session's owner has to act on. It carries what the owner
/// needs, so a cleared transcript does not lose it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionKind {
    TurnStarted {
        turn_id: String,
        /// The command that sent the prompt.
        command_id: String,
    },
    /// Also for a turn that is not the current one: its prompt is over.
    TurnEnded {
        /// `None` when the Controller ended the turn itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
        stop_reason: String,
    },
    /// The worker gives a prompt back that never reached the agent. The owner
    /// decides what happens to it; nothing sends it again by itself.
    PromptUndelivered {
        command_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cmid: Option<String>,
        content: Vec<serde_json::Value>,
        error: String,
    },
    /// The worker's output waits, because the events `first` to `through` are
    /// not stored and its replay did not bring them. Only the owner can go on
    /// without them ([`super::writer::TranscriptWriter::accept_missing`]).
    /// Whether it still waits is in [`super::writer::TranscriptWriter::held`].
    OutputHeld {
        worker_epoch: String,
        first: u64,
        through: u64,
    },
    /// The agent's own ID of the conversation.
    NativeId {
        agent_session_id: String,
        /// The conversation already has history.
        materialized: bool,
    },
    PermissionRequested {
        request_id: String,
    },
    PermissionResolved {
        request_id: String,
        option_id: Option<String>,
    },
    /// The worker crashed, exited or did not survive a restart.
    WorkerStopped {
        status: Status,
        detail: Option<String>,
    },
}

impl DecisionKind {
    /// What a transcript event asks of the owner. `turn` is the turn that a
    /// turn end names.
    #[must_use]
    pub fn of(event: &Event, turn: Option<&str>) -> Option<Self> {
        match event {
            Event::TurnEnd { stop_reason, .. } => Some(Self::TurnEnded {
                turn_id: turn.map(str::to_owned),
                stop_reason: stop_reason.clone(),
            }),
            Event::PermissionRequest { request_id, .. } => Some(Self::PermissionRequested {
                request_id: request_id.clone(),
            }),
            Event::PermissionResolved {
                request_id,
                option_id,
            } => Some(Self::PermissionResolved {
                request_id: request_id.clone(),
                option_id: option_id.clone(),
            }),
            Event::Lifecycle {
                status: status @ (Status::Crashed | Status::Exited | Status::Interrupted),
                detail,
            } => Some(Self::WorkerStopped {
                status: *status,
                detail: detail.clone(),
            }),
            Event::Lifecycle { .. } | Event::Update { .. } => None,
        }
    }
}

/// An inbox entry, stored in the same commit as its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDecision {
    /// Unique in the session: the worker event or the Controller operation
    /// that caused it. A repeated commit adds nothing.
    pub source: String,
    /// The row of the event, or the next free sequence when it has none.
    pub row_seq: u64,
    pub kind: DecisionKind,
}

/// A Controller operation that a repeated request must not apply again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedOp {
    pub op_id: String,
    /// The row of the operation, or the next free sequence when it adds none.
    pub seq: u64,
}

/// Rows of this session that a fork reads. The fork may read them once the
/// commit is durable, and they stay until it gives them up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkHold {
    /// The session that reads the rows.
    pub fork_id: String,
    /// Where the transcript began at that moment.
    pub from: u64,
    pub before: u64,
}

/// Everything one session changed since its last commit.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionCommit {
    pub session_id: String,
    /// The conversation was cleared: the transcript now starts here. Older
    /// rows are deleted, except the ones a fork reads.
    pub cleared_before: Option<u64>,
    /// The stored `next_seq` that this commit goes on from. `None` for an
    /// import, which replaces the state.
    pub continues: Option<u64>,
    pub next_seq: u64,
    pub freeze_floor: u64,
    /// The state after every event up to the positions below.
    pub projection: ProjectionState,
    pub forks: Vec<ForkHold>,
    pub rows: Vec<RowWrite>,
    pub positions: Vec<Position>,
    pub skipped: Vec<Skipped>,
    pub decisions: Vec<NewDecision>,
    pub ops: Vec<AppliedOp>,
}

/// One group commit. Applying it again changes nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct Commit {
    pub at_ms: i64,
    /// About what it writes to the ledger, without its Objects.
    pub bytes: usize,
    pub sessions: Vec<SessionCommit>,
    /// What its rows say about incidents, oldest first. Ignored for a row that
    /// the ledger has already, and while the main Store has the incidents.
    pub incidents: Vec<RowIncident>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredRow {
    pub seq: u64,
    pub payload: serde_json::Value,
    pub open: OpenKind,
}

/// The newest row of an anchor key since the last clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAnchor {
    pub key: String,
    pub seq: u64,
    /// For a subagent: its snapshot in that row.
    pub snapshot: Option<SnapshotMark>,
}

/// What the writer needs to continue a session. Closed rows are not part of
/// it, so its size does not grow with the transcript.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredSession {
    pub next_seq: u64,
    pub freeze_floor: u64,
    pub cleared_before: u64,
    pub projection: ProjectionState,
    pub open_rows: Vec<StoredRow>,
    pub anchors: Vec<StoredAnchor>,
    pub positions: Vec<Position>,
    /// The most recent operations, oldest first.
    pub ops: Vec<AppliedOp>,
}

/// The content of a stored row.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Inline(serde_json::Value),
    /// The digest of an Object that holds the JSON. Read it from the CAS
    /// after the ledger's lock is released.
    Object(String),
}

/// Who reads a page of a session's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader<'a> {
    /// The session itself, from its last clear on.
    Session,
    /// The fork with this session ID, only the rows held for it.
    Fork(&'a str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageRow {
    pub seq: u64,
    pub body: Body,
}

/// Who consumes a session's decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Hub,
    Actor,
}

impl Owner {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Actor => "actor",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Commit order, over all sessions.
    pub id: i64,
    pub session_id: String,
    pub source: String,
    pub row_seq: u64,
    pub kind: DecisionKind,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consumption {
    /// This call consumed it. Commit its effects in the same transaction.
    First,
    /// It was consumed before; its effects are already committed.
    Repeated,
    /// The session has another owner now, or the entry is gone.
    Refused,
}

/// The storage seam. The home ledger implements it; one process holds the
/// writer lease of a home, which is what fences an older writer.
pub trait TranscriptRecord {
    fn load(&mut self, session_id: &str) -> Result<Option<StoredSession>>;

    /// All of it or nothing, and durable on success. An error may also mean
    /// that the reply was lost, so the writer repeats the identical commit.
    fn commit(&mut self, commit: &Commit) -> Result<()>;
}
