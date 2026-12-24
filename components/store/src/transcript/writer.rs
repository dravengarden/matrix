//! The one writer of the transcript record.
//!
//! [`TranscriptWriter`] does no I/O and reads no clock. The host feeds it
//! worker events and Controller operations, sends the returned live events to
//! clients at once, and commits whenever [`TranscriptWriter::prepare`] returns
//! something. Accepting input never waits for a commit: while one is in
//! flight, later input collects for the next one.
//!
//! A commit holds every unsaved change of its sessions, so the stored rows are
//! always a prefix of the session's history that ends at D.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

mod decided;
pub use decided::{Change, Decided, Output, Refusal};

use anyhow::{Context as _, Result, ensure};

use super::position::{Admitted, Arrival, Held, Observation, Position, Positions, SkipReason};
use super::projection::{Incoming, ProjectionState};
use super::record::{
    AppliedOp, Commit, DecisionKind, ForkHold, NewDecision, RowWrite, SessionCommit, StoredSession,
    TranscriptRecord,
};
use super::sqlite::{self, RECENT_OPS};
use crate::agent_model::Event;
use crate::artifacts::EventPins;
use crate::model::Envelope;
use crate::persistence::blocks::{Input, OpenBlocks, RowChange, Step};
use crate::persistence::{compact_inbound_event, persisted_event_payload, take_persisted_cmid};
use crate::prompt_origin::DeliveryOrigin;
use crate::transcript_anchors::{SnapshotMark, anchor_key, mark_of};

#[derive(Debug, Clone, Copy)]
pub struct WriterPolicy {
    /// How long a change to an open block, or an event without a row, may stay
    /// unsaved. Everything else is due at once.
    pub checkpoint_ms: i64,
    /// About how much one commit writes. It can exceed this by the changes of
    /// one event. A session with more unsaved is split into several commits.
    pub commit_bytes: usize,
    /// First and longest delay before a failed commit is repeated.
    pub retry_ms: (i64, i64),
}

impl Default for WriterPolicy {
    fn default() -> Self {
        Self {
            checkpoint_ms: 1_500,
            commit_bytes: 1024 * 1024,
            retry_ms: (100, 5_000),
        }
    }
}

/// An event for connected clients, before anything is stored.
#[derive(Debug, Clone)]
pub struct Live {
    /// The delta as it arrived, under its own sequence.
    pub envelope: Envelope,
    /// The stored row it belongs to, if it has one.
    pub row_seq: Option<u64>,
}

#[derive(Debug)]
pub enum MachineOutcome {
    Applied {
        live: Vec<Live>,
    },
    /// Applied before. Nothing is projected again.
    Repeated,
    /// Reconnect so that the worker replays from `expected`.
    Gap {
        expected: u64,
    },
    /// The replay did not bring these events. The session's output is held,
    /// and stays with the worker, until [`TranscriptWriter::accept_missing`].
    Missing {
        first: u64,
        through: u64,
    },
}

/// One thing that a worker event says about the transcript.
#[derive(Debug, Clone)]
pub enum Observed {
    Event {
        event: Event,
        cmid: Option<String>,
        /// The turn that a turn end names.
        turn: Option<String>,
    },
    /// Something the session's owner has to know that is no transcript event.
    Decision(DecisionKind),
}

/// What a new worker event means.
#[derive(Debug, Clone)]
pub enum Reading {
    /// Nothing for an event that has no row.
    Observed(Vec<Observed>),
    /// The event is refused for good. It gets no row and is not projected.
    Discarded {
        reason: SkipReason,
        /// What the owner has to know all the same: a returned prompt must not
        /// vanish with the event that returned it.
        decisions: Vec<DecisionKind>,
    },
}

impl From<Vec<Observed>> for Reading {
    fn from(observed: Vec<Observed>) -> Self {
        Self::Observed(observed)
    }
}

impl From<Event> for Observed {
    fn from(event: Event) -> Self {
        Self::Event {
            event,
            cmid: None,
            turn: None,
        }
    }
}

/// A change by the Controller. It goes through the same writer as worker
/// output, which gives both one order.
#[derive(Debug, Clone)]
pub enum HubChange {
    /// The row may be dropped, if it repeats what the transcript says.
    Row {
        event: Event,
        cmid: Option<String>,
        /// Who sent the prompt that this row echoes.
        origin: Option<DeliveryOrigin>,
    },
    /// Expect the worker's echo of a prompt. Send the prompt only once the
    /// operation is durable, or its echo is not recognized after a crash.
    Dispatch {
        cmid: String,
        origin: DeliveryOrigin,
        blocks: usize,
    },
    /// The prompt was not sent, or came back.
    Withdraw { cmid: String },
    /// Freeze every row below `before_seq` for the session `fork_id`. It may
    /// read them once the operation is reported durable, and until
    /// [`super::sqlite::release_fork`].
    Freeze { before_seq: u64, fork_id: String },
    /// Clear the conversation. Sequences and worker positions go on, and rows
    /// frozen for a fork stay readable to it.
    Clear,
}

#[derive(Debug)]
pub struct HubOutcome {
    pub seq: u64,
    /// The operation was applied before; it may not be durable yet.
    pub repeated: bool,
    pub live: Vec<Live>,
}

/// What became durable for one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub session_id: String,
    pub ops: Vec<String>,
    /// The inbox of the session's owner has new entries.
    pub decided: bool,
}

#[derive(Debug, Default)]
pub struct WriteReport {
    pub settled: Vec<Settled>,
    /// Failed commits. The writer repeats them by itself.
    pub errors: Vec<anyhow::Error>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckDue {
    pub session_id: String,
    pub position: Position,
}

#[derive(PartialEq)]
enum CommitState {
    Ready { at_ms: i64 },
    InFlight,
    Retry { at_ms: i64 },
}

struct Outstanding {
    commit: SessionCommit,
    /// Held until the rows that name them are durable.
    _images: Vec<EventPins>,
    bytes: usize,
    state: CommitState,
    failures: u32,
}

#[derive(Default)]
struct SessionWriter {
    blocks: OpenBlocks,
    projection: ProjectionState,
    anchors: BTreeMap<String, u64>,
    /// The last snapshot of each subagent, by anchor key.
    snapshots: BTreeMap<String, SnapshotMark>,
    positions: Positions,
    next_seq: u64,
    /// `next_seq` at the last cut.
    cut_seq: u64,
    /// Digests of the last decided events, to recognize a repeated one.
    decided: VecDeque<(u64, decided::Digest)>,
    ops: VecDeque<AppliedOp>,
    /// Unsaved rows that are complete.
    settled: BTreeMap<u64, Envelope>,
    /// Saved rows that closed without another change.
    closed: BTreeSet<u64>,
    decisions: Vec<NewDecision>,
    new_ops: Vec<AppliedOp>,
    /// Where the session's own transcript starts.
    starts_at: u64,
    cleared: bool,
    forks: Vec<ForkHold>,
    /// When the oldest unsaved change should be committed.
    due_ms: Option<i64>,
    /// Commits to write one after the other. Only the first can be in flight.
    outstanding: VecDeque<Outstanding>,
    /// About how long each open row is.
    open_bytes: BTreeMap<u64, usize>,
    /// What each unsaved row will write, and the sum of all unsaved changes.
    unsaved: BTreeMap<u64, usize>,
    unsaved_bytes: usize,
    /// The images of unsaved rows.
    images: Vec<EventPins>,
}

/// What an unsaved change writes beside the content of rows.
const ENTRY_BYTES: usize = 512;

fn strip_nul(event: &mut Event) -> Result<()> {
    if let Event::Update { update } = event {
        crate::store::strip_nul(update);
        return Ok(());
    }
    let mut value = serde_json::to_value(&*event)?;
    crate::store::strip_nul(&mut value);
    *event = serde_json::from_value(value)?;
    Ok(())
}

/// The length of what is stored for a row.
fn row_bytes(row: &Envelope) -> usize {
    persisted_event_payload(row).map_or(0, |payload| payload.to_string().len())
}

impl SessionWriter {
    fn hydrate(session_id: &str, stored: StoredSession) -> Result<Self> {
        let mut open = Vec::with_capacity(stored.open_rows.len());
        let mut open_bytes = BTreeMap::new();
        for row in stored.open_rows {
            let mut payload = row.payload;
            open_bytes.insert(row.seq, payload.to_string().len());
            let cmid = take_persisted_cmid(&mut payload);
            let event = serde_json::from_value(payload)
                .with_context(|| format!("open row {} of {session_id}", row.seq))?;
            open.push((
                row.open,
                Envelope {
                    session_id: session_id.to_owned(),
                    seq: row.seq,
                    event,
                    cmid,
                },
            ));
        }
        let (mut anchors, mut snapshots) = (BTreeMap::new(), BTreeMap::new());
        for anchor in stored.anchors {
            if let Some(snapshot) = anchor.snapshot {
                snapshots.insert(anchor.key.clone(), snapshot);
            }
            anchors.insert(anchor.key, anchor.seq);
        }
        Ok(Self {
            blocks: OpenBlocks::hydrate(stored.freeze_floor, open)?,
            projection: stored.projection,
            anchors,
            snapshots,
            positions: Positions::hydrate(stored.positions),
            next_seq: stored.next_seq,
            cut_seq: stored.next_seq,
            starts_at: stored.cleared_before,
            ops: stored.ops.into(),
            open_bytes,
            ..Self::default()
        })
    }

    fn due_by(&mut self, at_ms: i64) {
        self.due_ms = Some(self.due_ms.map_or(at_ms, |due| due.min(at_ms)));
    }

    /// Note what an unsaved row will write.
    fn charge(&mut self, seq: u64, bytes: usize, open: bool) {
        let bytes = if sqlite::is_large(bytes, open) {
            ENTRY_BYTES
        } else {
            bytes + ENTRY_BYTES
        };
        let before = self.unsaved.insert(seq, bytes).unwrap_or(0);
        self.unsaved_bytes = (self.unsaved_bytes + bytes).saturating_sub(before);
    }

    /// Tell the session's owner, in the commit of the event that says it.
    fn decide(&mut self, source: String, row_seq: u64, kind: DecisionKind, now_ms: i64) {
        let bytes = serde_json::to_vec(&kind).map_or(0, |kind| kind.len());
        let inline = if sqlite::is_large(bytes, false) {
            0
        } else {
            bytes
        };
        self.unsaved_bytes += ENTRY_BYTES + inline;
        self.decisions.push(NewDecision {
            source,
            row_seq,
            kind,
        });
        self.due_by(now_ms);
    }

    /// Append one event, unless the projection drops it. Returns what clients
    /// see.
    fn push(
        &mut self,
        session_id: &str,
        mut incoming: Incoming,
        dispatched: Option<DeliveryOrigin>,
        source: (String, Option<&Admitted>),
        now_ms: i64,
    ) -> Option<Live> {
        compact_inbound_event(&mut incoming.event);
        let (source, admitted) = source;
        // Before the projection, which turns the end of another turn into a
        // notice. What it drops is no news for the owner either.
        let decision = DecisionKind::of(&incoming.event, incoming.turn.as_deref());
        let key = match &incoming.event {
            Event::Update { update } => anchor_key(update),
            _ => None,
        };
        let snapshot = key.as_ref().and_then(|key| self.snapshots.get(key));
        let seq = self.next_seq;
        let projected = self
            .projection
            .project(seq, snapshot, dispatched, incoming)
            .ok()?;
        self.next_seq += 1;
        let anchor = key.as_ref().and_then(|key| self.anchors.get(key).copied());
        if projected.snapshot.is_some()
            && let (Some(key), Event::Update { update }) = (key, &projected.event)
        {
            // Read back from the row, as after a restart.
            self.snapshots.insert(key, mark_of(update));
        }
        let envelope = Envelope {
            session_id: session_id.to_owned(),
            seq,
            event: projected.event,
            cmid: projected.cmid,
        };
        let step = self.blocks.step(Input::Event {
            envelope: envelope.clone(),
            anchor,
        });
        // Joining adds at most the event to a row.
        let bytes = serde_json::to_vec(&envelope.event).map_or(0, |event| event.len());
        let row_seq = self.apply(step, admitted, bytes, now_ms);
        self.projection
            .applied(&envelope.event, row_seq == Some(seq));
        if let Some(kind) = decision {
            self.decide(source, row_seq.unwrap_or(seq), kind, now_ms);
        }
        Some(Live { envelope, row_seq })
    }

    /// Note which rows a step changed, with `added` bytes. A closing block is
    /// due at once.
    fn apply(
        &mut self,
        step: Step,
        admitted: Option<&Admitted>,
        added: usize,
        now_ms: i64,
    ) -> Option<u64> {
        for row in step.closed {
            let bytes = row_bytes(&row);
            self.open_bytes.remove(&row.seq);
            // A large row moves out of the database when it closes, so it is
            // written once more.
            if self.positions.is_unsaved(row.seq) || sqlite::is_large(bytes, false) {
                self.charge(row.seq, bytes, false);
                self.positions.touch(row.seq, None);
                self.settled.insert(row.seq, row);
                self.due_by(now_ms);
            } else {
                self.closed.insert(row.seq);
            }
        }
        if let Some(placed) = step.placed {
            self.anchors.insert(placed.key, placed.seq);
        }
        let seq = match step.row {
            RowChange::None => return None,
            RowChange::OpenText { seq } | RowChange::OpenTool { seq, .. } => {
                let bytes = self.open_bytes.entry(seq).or_default();
                *bytes += added;
                let bytes = *bytes;
                self.charge(seq, bytes, true);
                seq
            }
            RowChange::Settled(row) => {
                let seq = row.seq;
                self.closed.remove(&seq);
                self.open_bytes.remove(&seq);
                self.charge(seq, row_bytes(&row), false);
                self.settled.insert(seq, *row);
                self.due_by(now_ms);
                seq
            }
        };
        self.positions.touch(seq, admitted);
        Some(seq)
    }

    fn clear(&mut self, now_ms: i64) {
        let step = self.blocks.step(Input::Clear);
        self.apply(step, None, 0, now_ms);
        self.anchors.clear();
        self.snapshots.clear();
        self.projection.clear();
        // What a fork reads may still be unsaved: keep it, drop the rest.
        let floor = self.blocks.freeze_floor();
        self.positions.drop_rows_from(floor);
        self.settled.split_off(&floor);
        self.closed.split_off(&floor);
        self.open_bytes.split_off(&floor);
        self.unsaved_bytes -= self.unsaved.split_off(&floor).values().sum::<usize>();
        self.starts_at = self.next_seq;
        self.cleared = true;
    }

    /// Take every unsaved change as the last commit to write.
    fn cut(&mut self, session_id: &str, now_ms: i64) {
        let cut = self.positions.begin_cut();
        self.due_ms = None;
        self.unsaved.clear();
        let bytes = std::mem::take(&mut self.unsaved_bytes);
        let mut settled = std::mem::take(&mut self.settled);
        let mut rows: Vec<RowWrite> = std::mem::take(&mut self.closed)
            .into_iter()
            .map(|seq| RowWrite {
                seq,
                payload: None,
                open: None,
                anchor_key: None,
                consumed: None,
            })
            .collect();
        let open: HashMap<_, _> = self
            .blocks
            .open_rows()
            .map(|(kind, row)| (row.seq, (kind, row)))
            .collect();
        for (seq, consumed) in cut.rows {
            let closed = settled.remove(&seq);
            let (kind, row) = match (&closed, open.get(&seq)) {
                (Some(row), _) => (None, row),
                (None, Some((kind, row))) => (Some(*kind), *row),
                (None, None) => unreachable!("an unsaved row is either open or settled"),
            };
            let payload = persisted_event_payload(row).expect("an event is JSON");
            if kind.is_some() {
                // The sum of its events is more than the joined row.
                self.open_bytes.insert(seq, payload.to_string().len());
            }
            rows.push(RowWrite {
                seq,
                payload: Some(payload),
                open: kind,
                anchor_key: match &row.event {
                    Event::Update { update } => anchor_key(update),
                    _ => None,
                },
                consumed,
            });
        }
        let commit = SessionCommit {
            session_id: session_id.to_owned(),
            cleared_before: std::mem::take(&mut self.cleared).then_some(self.starts_at),
            continues: Some(std::mem::replace(&mut self.cut_seq, self.next_seq)),
            next_seq: self.next_seq,
            freeze_floor: self.blocks.freeze_floor(),
            projection: self.projection.clone(),
            forks: std::mem::take(&mut self.forks),
            rows,
            positions: cut.positions,
            skipped: cut.skipped,
            decisions: std::mem::take(&mut self.decisions),
            ops: std::mem::take(&mut self.new_ops),
        };
        self.outstanding.push_back(Outstanding {
            commit,
            _images: std::mem::take(&mut self.images),
            bytes,
            state: CommitState::Ready { at_ms: now_ms },
            failures: 0,
        });
    }

    /// Close the current commit once it is large enough. Called between
    /// events: D cannot stop inside one.
    fn cut_if_full(&mut self, session_id: &str, limit: usize, now_ms: i64) {
        if self.unsaved_bytes >= limit {
            self.cut(session_id, now_ms);
        }
    }

    /// When the next commit can be written, and about how large it is.
    fn next_commit(&self) -> Option<(i64, usize)> {
        match self.outstanding.front() {
            Some(first) => match first.state {
                CommitState::Ready { at_ms } | CommitState::Retry { at_ms } => {
                    Some((at_ms, first.bytes))
                }
                CommitState::InFlight => None,
            },
            None => self.due_ms.map(|due| (due, self.unsaved_bytes)),
        }
    }
}

pub struct TranscriptWriter {
    policy: WriterPolicy,
    sessions: HashMap<String, SessionWriter>,
    /// The sessions of the commit being written.
    in_flight: Vec<String>,
}

impl TranscriptWriter {
    #[must_use]
    pub fn new(policy: WriterPolicy) -> Self {
        Self {
            policy,
            sessions: HashMap::new(),
            in_flight: Vec::new(),
        }
    }

    /// Load a session before its first input. A session without a record
    /// starts with [`StoredSession::default`]. Does nothing when it is open.
    pub fn open(&mut self, session_id: &str, stored: StoredSession) -> Result<()> {
        if !self.sessions.contains_key(session_id) {
            let session = SessionWriter::hydrate(session_id, stored)?;
            self.sessions.insert(session_id.to_owned(), session);
        }
        Ok(())
    }

    #[must_use]
    pub fn is_open(&self, session_id: &str) -> bool {
        self.sessions.contains_key(session_id)
    }

    /// Release an idle session. Returns `false`, and keeps it, while anything
    /// is unsaved or unacknowledged.
    pub fn close(&mut self, session_id: &str) -> bool {
        let idle = self.sessions.get(session_id).is_none_or(|session| {
            session.due_ms.is_none()
                && session.outstanding.is_empty()
                && session.positions.acks_due().is_empty()
        });
        if idle {
            self.sessions.remove(session_id);
        }
        idle
    }

    /// Release a session that somebody else writes from now on, with the rows
    /// that it still changes. It has nothing unsaved.
    pub fn give_up(&mut self, session_id: &str) -> Option<OpenBlocks> {
        let session = self.sessions.remove(session_id)?;
        Some(session.blocks)
    }

    /// Drop a session that is about to be deleted, with everything unsaved.
    /// Returns `false`, and keeps it, while its commit is in flight.
    pub fn discard(&mut self, session_id: &str) -> bool {
        let idle = !self.in_flight.iter().any(|id| id == session_id);
        if idle {
            self.sessions.remove(session_id);
        }
        idle
    }

    fn session(&mut self, session_id: &str) -> Result<&mut SessionWriter> {
        self.sessions
            .get_mut(session_id)
            .with_context(|| format!("transcript of {session_id} is not open"))
    }

    /// Keep the images of the next event from the collector until its row is
    /// durable. Call it right before the event itself.
    pub fn keep_images(&mut self, session_id: &str, images: EventPins) -> Result<()> {
        self.session(session_id)?.images.push(images);
        Ok(())
    }

    /// Take one worker event. `read` says what it means for the transcript and
    /// runs only when the event is new. What it observes must depend on nothing
    /// but the event, because a replay asks again. When it fails, nothing
    /// changed and the event can be offered again.
    pub fn machine(
        &mut self,
        session_id: &str,
        (worker_epoch, runtime_seq): (&str, u64),
        arrival: Arrival,
        now_ms: i64,
        read: impl FnOnce() -> Result<Reading>,
    ) -> Result<MachineOutcome> {
        let checkpoint = now_ms.saturating_add(self.policy.checkpoint_ms);
        let limit = self.policy.commit_bytes;
        let session = self.session(session_id)?;
        let held: Vec<_> = session.positions.held().collect();
        let admitted = match session
            .positions
            .observe(worker_epoch, runtime_seq, arrival)
        {
            Observation::Apply(admitted) => admitted,
            Observation::Repeat { .. } => return Ok(MachineOutcome::Repeated),
            Observation::Gap { expected } => return Ok(MachineOutcome::Gap { expected }),
            Observation::Missing { first, through } => {
                let gap = Held {
                    worker_epoch: worker_epoch.to_owned(),
                    first,
                    through,
                };
                // Every reconnect reports it again.
                if !held.contains(&gap) {
                    tracing::error!(
                        session_id,
                        worker_epoch,
                        first,
                        through,
                        "worker output is held: its replay misses events that are not stored"
                    );
                    let kind = DecisionKind::OutputHeld {
                        worker_epoch: gap.worker_epoch,
                        first,
                        through,
                    };
                    let source = format!("held:{worker_epoch}:{first}:{through}");
                    session.decide(source, session.next_seq, kind, now_ms);
                }
                return Ok(MachineOutcome::Missing { first, through });
            }
        };
        let mut observed = match read()? {
            Reading::Observed(observed) => observed,
            Reading::Discarded { reason, decisions } => {
                for (index, kind) in decisions.into_iter().enumerate() {
                    let source = format!("m:{worker_epoch}:{runtime_seq}:{index}");
                    session.decide(source, session.next_seq, kind, now_ms);
                }
                tracing::warn!(
                    session_id,
                    worker_epoch,
                    runtime_seq,
                    reason = reason.as_str(),
                    "a worker event is discarded for good"
                );
                session.positions.discard(admitted, reason);
                session.unsaved_bytes += ENTRY_BYTES;
                session.due_by(checkpoint);
                session.cut_if_full(session_id, limit, now_ms);
                return Ok(MachineOutcome::Applied { live: Vec::new() });
            }
        };
        for item in &mut observed {
            if let Observed::Event { event, .. } = item {
                strip_nul(event)?;
            }
        }
        let mut live = Vec::new();
        for (index, item) in observed.into_iter().enumerate() {
            let source = format!("m:{worker_epoch}:{runtime_seq}:{index}");
            let incoming = match item {
                Observed::Event { event, cmid, turn } => Incoming {
                    event,
                    cmid,
                    from_worker: true,
                    turn,
                },
                Observed::Decision(kind) => {
                    if let DecisionKind::TurnStarted { turn_id, .. } = &kind {
                        session.projection.turn_started(turn_id);
                    }
                    session.decide(source, session.next_seq, kind, now_ms);
                    continue;
                }
            };
            let source = (source, Some(&admitted));
            live.extend(session.push(session_id, incoming, None, source, now_ms));
        }
        session.positions.consume(admitted);
        session.due_by(checkpoint);
        session.cut_if_full(session_id, limit, now_ms);
        Ok(MachineOutcome::Applied { live })
    }

    /// The gaps that hold the session's output now, for the owner to see. A
    /// gap is known again once the worker reconnects after a restart.
    pub fn held(&self, session_id: &str) -> impl Iterator<Item = Held> {
        let session = self.sessions.get(session_id);
        session
            .into_iter()
            .flat_map(|session| session.positions.held())
    }

    /// Go on after a gap that [`MachineOutcome::Missing`] reported, then offer
    /// the held event again. The reason is stored with the position.
    pub fn accept_missing(
        &mut self,
        session_id: &str,
        worker_epoch: &str,
        through: u64,
        reason: SkipReason,
        now_ms: i64,
    ) -> Result<()> {
        let session = self.session(session_id)?;
        ensure!(
            session
                .positions
                .accept_missing(worker_epoch, through, reason),
            "no such gap in the output of {session_id}, or not for this reason"
        );
        session.due_by(now_ms);
        Ok(())
    }

    /// Apply one Controller change. `op_id` names it: a caller that did not
    /// see it become durable repeats it with the same ID.
    pub fn hub(
        &mut self,
        session_id: &str,
        op_id: &str,
        change: HubChange,
        now_ms: i64,
    ) -> Result<HubOutcome> {
        ensure!(!op_id.is_empty(), "missing operation ID");
        let limit = self.policy.commit_bytes;
        let session = self.session(session_id)?;
        if let Some(op) = session.ops.iter().find(|op| op.op_id == op_id) {
            return Ok(HubOutcome {
                seq: op.seq,
                repeated: true,
                live: Vec::new(),
            });
        }
        let mut live = Vec::new();
        let mut seq = session.next_seq;
        match change {
            HubChange::Row {
                mut event,
                cmid,
                origin,
            } => {
                strip_nul(&mut event)?;
                let incoming = Incoming {
                    event,
                    cmid,
                    from_worker: false,
                    turn: None,
                };
                let source = (format!("h:{op_id}"), None);
                if let Some(pushed) = session.push(session_id, incoming, origin, source, now_ms) {
                    seq = pushed.row_seq.unwrap_or(seq);
                    live.push(pushed);
                }
            }
            HubChange::Dispatch {
                cmid,
                origin,
                blocks,
            } => session.projection.arm(&cmid, origin, blocks),
            HubChange::Withdraw { cmid } => session.projection.disarm(&cmid),
            HubChange::Freeze {
                before_seq,
                fork_id,
            } => {
                ensure!(
                    (session.starts_at..=session.next_seq).contains(&before_seq),
                    "cannot freeze rows that do not exist"
                );
                ensure!(!fork_id.is_empty() && fork_id != session_id, "invalid fork");
                let step = session.blocks.step(Input::Freeze { before_seq });
                session.apply(step, None, 0, now_ms);
                session.forks.push(ForkHold {
                    fork_id,
                    from: session.starts_at,
                    before: before_seq,
                });
            }
            HubChange::Clear => session.clear(now_ms),
        }
        let op = AppliedOp {
            op_id: op_id.to_owned(),
            seq,
        };
        // Unsaved operations stay in `new_ops`; only old ones leave the window.
        if session.ops.len() >= RECENT_OPS {
            session.ops.pop_front();
        }
        session.ops.push_back(op.clone());
        session.new_ops.push(op);
        session.unsaved_bytes += ENTRY_BYTES;
        session.due_by(now_ms);
        session.cut_if_full(session_id, limit, now_ms);
        Ok(HubOutcome {
            seq,
            repeated: false,
            live,
        })
    }

    /// Make every unsaved change due now, for a barrier or a shutdown.
    pub fn flush(&mut self) {
        for session in self.sessions.values_mut() {
            if session.due_ms.is_some() {
                session.due_ms = Some(i64::MIN);
            }
            if let Some(Outstanding {
                state: CommitState::Retry { at_ms },
                ..
            }) = session.outstanding.front_mut()
            {
                *at_ms = i64::MIN;
            }
        }
    }

    /// Make the unsaved changes of one session due now, for whoever waits for
    /// them. A failed commit keeps its delay.
    pub fn flush_session(&mut self, session_id: &str) {
        if let Some(session) = self.sessions.get_mut(session_id)
            && session.due_ms.is_some()
        {
            session.due_ms = Some(i64::MIN);
        }
    }

    /// About how much of the session is not durable. `None` when all of it is.
    #[must_use]
    pub fn unsaved(&self, session_id: &str) -> Option<usize> {
        let session = self.sessions.get(session_id)?;
        let cut: usize = session.outstanding.iter().map(|cut| cut.bytes).sum();
        (session.due_ms.is_some() || !session.outstanding.is_empty())
            .then_some(cut.saturating_add(session.unsaved_bytes))
    }

    /// When [`Self::prepare`] next has work. `None` when nothing is unsaved,
    /// or until the commit in flight is reported.
    #[must_use]
    pub fn next_due_ms(&self) -> Option<i64> {
        if !self.in_flight.is_empty() {
            return None;
        }
        self.sessions
            .values()
            .filter_map(|session| Some(session.next_commit()?.0))
            .min()
    }

    /// The next commit, if one is due: one group for the sessions that have
    /// waited longest, up to [`WriterPolicy::commit_bytes`]. Report it with
    /// [`Self::settled`] or [`Self::failed`] before the next call.
    ///
    /// A failed session commit is repeated alone, so a session that cannot be
    /// stored holds back only itself.
    pub fn prepare(&mut self, now_ms: i64) -> Option<Commit> {
        if !self.in_flight.is_empty() {
            return None;
        }
        let retry = self
            .sessions
            .iter()
            .filter_map(|(id, session)| match session.outstanding.front()?.state {
                CommitState::Retry { at_ms } if at_ms <= now_ms => Some((at_ms, id.clone())),
                _ => None,
            })
            .min();
        let due = if let Some((_, id)) = retry {
            vec![id]
        } else {
            let mut due: Vec<_> = self
                .sessions
                .iter()
                .filter_map(|(id, session)| Some((session.next_commit()?, id)))
                .filter(|((at_ms, _), _)| *at_ms <= now_ms)
                .collect();
            due.sort_unstable();
            let mut bytes = 0;
            due.into_iter()
                .take_while(|((_, size), _)| {
                    let first = bytes == 0;
                    bytes += size.max(&1);
                    first || bytes <= self.policy.commit_bytes
                })
                .map(|(_, id)| id.clone())
                .collect()
        };
        let (mut commits, mut bytes) = (Vec::new(), 0);
        for id in due {
            let Some(session) = self.sessions.get_mut(&id) else {
                continue;
            };
            if session.outstanding.is_empty() {
                session.cut(&id, now_ms);
            }
            if let Some(outstanding) = session.outstanding.front_mut() {
                outstanding.state = CommitState::InFlight;
                commits.push(outstanding.commit.clone());
                bytes += outstanding.bytes;
                self.in_flight.push(id);
            }
        }
        (!commits.is_empty()).then_some(Commit {
            at_ms: now_ms,
            bytes,
            sessions: commits,
            incidents: Vec::new(),
        })
    }

    /// The commit is durable: D moves, and acknowledgements become due.
    pub fn settled(&mut self) -> Vec<Settled> {
        let mut settled = Vec::new();
        for session_id in std::mem::take(&mut self.in_flight) {
            let Some(session) = self.sessions.get_mut(&session_id) else {
                continue;
            };
            let Some(outstanding) = session.outstanding.pop_front() else {
                continue;
            };
            session.positions.settle_cut();
            settled.push(Settled {
                session_id,
                decided: !outstanding.commit.decisions.is_empty(),
                ops: outstanding
                    .commit
                    .ops
                    .into_iter()
                    .map(|op| op.op_id)
                    .collect(),
            });
        }
        settled
    }

    /// The commit failed, or its outcome is unknown. The same content is
    /// repeated later, and D stays.
    pub fn failed(&mut self, now_ms: i64) {
        let (first, longest) = self.policy.retry_ms;
        for session_id in std::mem::take(&mut self.in_flight) {
            if let Some(outstanding) = self
                .sessions
                .get_mut(&session_id)
                .and_then(|session| session.outstanding.front_mut())
            {
                let delay = first
                    .saturating_mul(1 << outstanding.failures.min(16))
                    .min(longest);
                outstanding.failures = outstanding.failures.saturating_add(1);
                outstanding.state = CommitState::Retry {
                    at_ms: now_ms.saturating_add(delay),
                };
            }
        }
    }

    /// Sessions whose last commit failed, with the number of attempts.
    pub fn failing(&self) -> impl Iterator<Item = (&str, u32)> {
        self.sessions.iter().filter_map(|(id, session)| {
            let failures = session.outstanding.front()?.failures;
            (failures > 0).then_some((id.as_str(), failures))
        })
    }

    /// Acknowledgements to send, never beyond D. Whoever sends them runs
    /// beside the reader of the Machine connection, not in front of it.
    #[must_use]
    pub fn acks_due(&self) -> Vec<AckDue> {
        self.sessions
            .iter()
            .flat_map(|(id, session)| {
                session
                    .positions
                    .acks_due()
                    .into_iter()
                    .map(|position| AckDue {
                        session_id: id.clone(),
                        position,
                    })
            })
            .collect()
    }

    pub fn ack_sent(&mut self, ack: &AckDue) {
        if let Some(session) = self.sessions.get_mut(&ack.session_id) {
            session
                .positions
                .ack_sent(&ack.position.worker_epoch, ack.position.durable);
        }
    }

    /// Write everything that is due at `now_ms`. A host whose record commits
    /// on another thread calls the three steps itself instead.
    pub fn write_due(&mut self, record: &mut impl TranscriptRecord, now_ms: i64) -> WriteReport {
        let mut report = WriteReport::default();
        while let Some(commit) = self.prepare(now_ms) {
            match record.commit(&commit) {
                Ok(()) => report.settled.extend(self.settled()),
                Err(error) => {
                    self.failed(now_ms);
                    report.errors.push(error);
                }
            }
        }
        report
    }
}
