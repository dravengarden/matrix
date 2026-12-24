//! Input that is already decided: its owner projected and numbered the events.
//!
//! The owner is the Hub now, and the Session actor in Stage 7. Both use
//! [`TranscriptWriter::decided`] and nothing else. The writer does not decide
//! again, but it checks: the events must go on exactly where the record ends.
//! After a refusal nothing has changed, and the caller has to hold the session.

use sha2::Digest as _;

use super::*;
use crate::transcript_anchors::SUBAGENT_PREFIX;

/// How many events a repeated one is compared with.
const REMEMBERED: usize = 1_024;

pub(super) type Digest = [u8; 32];

/// The worker event that rows come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub worker_epoch: String,
    pub runtime_seq: u64,
    /// Why the event itself is refused for good, if it is.
    pub skipped: Option<SkipReason>,
}

/// What the Controller does to the rows without an event. A repeated one has no
/// effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The rows below never change again, because a fork is about to show them.
    Freeze { before_seq: u64 },
    /// The conversation was cleared, and a new one begins at `from`.
    Clear { from: u64 },
}

/// One step of a session's history: a worker event with everything that it
/// caused, or one change by the Controller.
#[derive(Debug, Clone, Default)]
pub struct Decided {
    /// In the order of their sequences. Also those that get no row.
    pub events: Vec<Envelope>,
    /// Sequences whose event must not be kept, although it counts.
    pub without_row: BTreeSet<u64>,
    pub output: Option<Output>,
    /// Alone in its step.
    pub change: Option<Change>,
}

/// Why a step does not fit the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The record does not have this session.
    NotKept,
    /// The event belongs to another session.
    OtherSession,
    /// The record goes on at `expected`.
    Gap { expected: u64, found: u64 },
    /// The record has something else at this sequence, or cannot show that it
    /// is the same.
    Different { seq: u64 },
    /// The event cannot be stored.
    Invalid { seq: u64 },
    /// The worker's events before this one are not stored.
    MissingOutput { runtime_seq: u64 },
    /// The step repeats only in part.
    Mixed,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotKept => f.write_str("the ledger does not keep this transcript"),
            Self::OtherSession => f.write_str("an event belongs to another session"),
            Self::Gap { expected, found } => {
                write!(f, "the transcript goes on at {expected}, not at {found}")
            }
            Self::Different { seq } => write!(f, "sequence {seq} is stored with other content"),
            Self::Invalid { seq } => write!(f, "the event at {seq} cannot be stored"),
            Self::MissingOutput { runtime_seq } => {
                write!(f, "worker events before {runtime_seq} are not stored")
            }
            Self::Mixed => f.write_str("a step repeats only in part"),
        }
    }
}

impl std::error::Error for Refusal {}

fn digest(envelope: &Envelope) -> Digest {
    let bytes = serde_json::to_vec(&(&envelope.event, &envelope.cmid)).unwrap_or_default();
    sha2::Sha256::digest(bytes).into()
}

impl SessionWriter {
    /// Whether the event is stored already. `stored` reads the row at its
    /// sequence, which only a closed row can answer: an open one has joined
    /// more than the event.
    fn has(&self, envelope: &Envelope, stored: &impl Fn(u64) -> Option<serde_json::Value>) -> bool {
        let seq = envelope.seq;
        let remembered = self.decided.iter().find(|(at, _)| *at == seq);
        match remembered {
            Some((_, known)) => *known == digest(envelope),
            None => {
                stored(seq).is_some_and(|row| Some(row) == persisted_event_payload(envelope).ok())
            }
        }
    }

    fn note(&mut self, envelope: &Envelope) {
        if self.decided.len() >= REMEMBERED {
            self.decided.pop_front();
        }
        self.decided.push_back((envelope.seq, digest(envelope)));
        self.next_seq = envelope.seq + 1;
    }

    fn change(&mut self, change: Change, now_ms: i64) -> Result<bool, Refusal> {
        let (Change::Freeze { before_seq: at } | Change::Clear { from: at }) = change;
        let expected = self.next_seq;
        match change {
            Change::Freeze { .. } if at <= self.blocks.freeze_floor() => return Ok(false),
            Change::Clear { .. } if at <= self.starts_at => return Ok(false),
            Change::Freeze { .. } if at <= expected => {
                let step = self.blocks.step(Input::Freeze { before_seq: at });
                self.apply(step, None, 0, now_ms);
            }
            Change::Clear { .. } if at == expected => self.clear(now_ms),
            _ => {
                return Err(Refusal::Gap {
                    expected,
                    found: at,
                });
            }
        }
        self.due_by(now_ms);
        Ok(true)
    }

    fn append(&mut self, envelope: Envelope, admitted: Option<&Admitted>, now_ms: i64) {
        let seq = envelope.seq;
        self.note(&envelope);
        let anchor = match &envelope.event {
            Event::Update { update } => anchor_key(update).map(|key| (key, update)),
            _ => None,
        };
        let anchor = anchor.and_then(|(key, update)| {
            if key.starts_with(SUBAGENT_PREFIX) {
                self.snapshots.insert(key.clone(), mark_of(update));
            }
            self.anchors.get(&key).copied()
        });
        // Joining adds at most the event to a row.
        let bytes = serde_json::to_vec(&envelope.event).map_or(0, |event| event.len());
        let step = self.blocks.step(Input::Event {
            envelope: envelope.clone(),
            anchor,
        });
        let row = self.apply(step, admitted, bytes, now_ms);
        self.projection.applied(&envelope.event, row == Some(seq));
    }
}

impl TranscriptWriter {
    /// Where the open session goes on.
    #[must_use]
    pub fn next_seq(&self, session_id: &str) -> Option<u64> {
        Some(self.sessions.get(session_id)?.next_seq)
    }

    /// Take one decided step, all of it or nothing. `false` says that the
    /// record has it already. `stored` is the row at a sequence as the record
    /// has it; it is asked only about a step that seems to be a repeated one.
    ///
    /// No inbox entry is written: who decided the step knows what it means.
    pub fn decided(
        &mut self,
        session_id: &str,
        mut step: Decided,
        now_ms: i64,
        stored: impl Fn(u64) -> Option<serde_json::Value>,
    ) -> Result<bool, Refusal> {
        let checkpoint = now_ms.saturating_add(self.policy.checkpoint_ms);
        let limit = self.policy.commit_bytes;
        let session = self.sessions.get_mut(session_id).ok_or(Refusal::NotKept)?;
        if let Some(change) = step.change {
            if !step.events.is_empty() || step.output.is_some() {
                return Err(Refusal::Mixed);
            }
            return session.change(change, now_ms);
        }
        let (mut expected, mut repeated, mut new) = (session.next_seq, false, false);
        for envelope in &mut step.events {
            if envelope.session_id != session_id {
                return Err(Refusal::OtherSession);
            }
            compact_inbound_event(&mut envelope.event);
            let seq = envelope.seq;
            if let Err(error) = strip_nul(&mut envelope.event) {
                tracing::error!(session_id, seq, %error, "an event is not JSON");
                return Err(Refusal::Invalid { seq });
            }
            if seq < session.next_seq {
                if !session.has(envelope, &stored) {
                    return Err(Refusal::Different { seq });
                }
                repeated = true;
            } else if seq == expected {
                expected += 1;
                new = true;
            } else {
                return Err(Refusal::Gap {
                    expected,
                    found: seq,
                });
            }
        }
        if repeated && new {
            return Err(Refusal::Mixed);
        }
        let mut admitted = None;
        if let Some(output) = &step.output {
            let (epoch, at) = (&output.worker_epoch, output.runtime_seq);
            match session.positions.observe(epoch, at, Arrival::Later) {
                Observation::Apply(one) if !repeated => admitted = Some(one),
                Observation::Repeat { .. } if !new => return Ok(false),
                Observation::Apply(_) | Observation::Repeat { .. } => return Err(Refusal::Mixed),
                Observation::Gap { .. } | Observation::Missing { .. } => {
                    return Err(Refusal::MissingOutput { runtime_seq: at });
                }
            }
        } else if !new {
            return Ok(false);
        }
        for envelope in step.events {
            if step.without_row.contains(&envelope.seq) {
                session.note(&envelope);
            } else {
                session.append(envelope, admitted.as_ref(), now_ms);
            }
        }
        match (admitted, step.output.and_then(|output| output.skipped)) {
            (Some(admitted), Some(reason)) => session.positions.discard(admitted, reason),
            (Some(admitted), None) => session.positions.consume(admitted),
            (None, _) => {}
        }
        session.due_by(checkpoint);
        session.cut_if_full(session_id, limit, now_ms);
        Ok(true)
    }
}
