//! D, the last durable worker event of one session, as a pure protocol.
//!
//! A worker numbers its events from one within its epoch and keeps each one
//! until it is acknowledged. For every epoch [`Positions`] tracks how far the
//! events were applied in memory and how far they are durable (D). Only D is
//! acknowledged, so a crash loses nothing the worker has already dropped.
//!
//! **Which rows hold which events.** A joined row consumes many events, and a
//! long tool call stays open while later rows close. [`Positions`] therefore
//! keeps the range of events every unsaved row consumed. A [`Cut`] names all of
//! those rows, and D moves to its end in the same commit. A commit that left
//! one of them out would either acknowledge an event that is not stored, or
//! store rows beyond D that the replay then writes twice.
//!
//! **Gaps.** A gap never closes by itself. In the middle of a connection it
//! asks for a reconnect. At the start of one, a replay has already happened and
//! did not bring the events ([`Observation::Missing`]). That should mean that a
//! Controller acknowledged them:
//!
//! - the worker drops an event only for an acknowledgement (`Shared::ack`), and
//!   sends its whole outbox, oldest first, on every new broker connection;
//! - the broker notes the oldest event it has not seen acknowledged and, for a
//!   new Controller, forwards nothing before that one
//!   (`machine_broker/wrap_up.rs`: `arm_worker_replay`, `replay_gate`).
//!
//! It is still only an inference. It depends on the broker release of every
//! Machine and on the reader of the connection reporting [`Arrival`] correctly.
//! So this module does not skip the events: it neither applies nor acknowledges
//! anything beyond them until [`Positions::accept_missing`] names the reason,
//! which is stored. The worker keeps everything until then.

use std::collections::{BTreeMap, VecDeque};

/// Where in its connection an event arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// The first event of this session and epoch on a new Machine connection.
    First,
    Later,
}

/// The durable position of one worker epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub worker_epoch: String,
    pub durable: u64,
}

/// Why the position may pass events that this record never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The Hub acknowledged them before this record had a position for the
    /// epoch, so they belong to the history imported from its store.
    Handover,
    /// The session's owner was shown the gap and chose to go on without them.
    OwnerAccepted,
    /// Account admission refused the event for good.
    Refused,
    /// Account admission kept failing, and one session must not hold up its
    /// whole Machine.
    RetriesExhausted,
}

impl SkipReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Handover => "handover",
            Self::OwnerAccepted => "owner_accepted",
            Self::Refused => "refused",
            Self::RetriesExhausted => "retries_exhausted",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let all = [
            Self::Handover,
            Self::OwnerAccepted,
            Self::Refused,
            Self::RetriesExhausted,
        ];
        all.into_iter().find(|reason| reason.as_str() == name)
    }
}

/// Events that the position passed without storing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub worker_epoch: String,
    pub first: u64,
    pub through: u64,
    pub reason: SkipReason,
}

/// Output that waits because the events before it are not stored: `first` to
/// `through` are missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub worker_epoch: String,
    pub first: u64,
    pub through: u64,
}

/// The events of one epoch that a row consumed since it was last saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consumed {
    pub worker_epoch: String,
    pub first: u64,
    pub last: u64,
}

/// Permission to apply one new event. Pass it to [`Positions::consume`] once
/// the rows are updated.
#[derive(Debug, PartialEq, Eq)]
pub struct Admitted {
    worker_epoch: String,
    runtime_seq: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Observation {
    /// The next event: apply it.
    Apply(Admitted),
    /// Already applied. A durable one is acknowledged again; one that is not
    /// durable yet is acknowledged after its commit.
    Repeat { durable: bool },
    /// Events are missing on a live connection. Do not apply this one;
    /// reconnect so that the worker replays from `expected`.
    Gap { expected: u64 },
    /// The worker's replay starts after events that are not stored. Do not
    /// apply this one, and show the gap: only [`Positions::accept_missing`]
    /// lets the epoch go on.
    Missing { first: u64, through: u64 },
}

/// Everything unsaved at one moment. Commit it as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    /// Row sequence and the latest events it consumed; `None` for a row that
    /// only the Controller wrote.
    pub rows: BTreeMap<u64, Option<Consumed>>,
    pub positions: Vec<Position>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, Default)]
struct Epoch {
    applied: u64,
    /// The end of the last cut, committed or not.
    cut: u64,
    durable: u64,
    acknowledged: u64,
    /// The last event of the replay being skipped.
    repeating: Option<u64>,
    /// The end of the gap reported at the start of the current replay.
    missing: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Positions {
    epochs: BTreeMap<String, Epoch>,
    rows: BTreeMap<u64, Option<Consumed>>,
    skipped: Vec<Skipped>,
    /// The positions of the cuts that are not durable yet, oldest first.
    outstanding: VecDeque<Vec<Position>>,
}

impl Positions {
    /// Resume from the stored positions.
    #[must_use]
    pub fn hydrate(stored: impl IntoIterator<Item = Position>) -> Self {
        let epochs = stored
            .into_iter()
            .map(|position| {
                let at = position.durable;
                let epoch = Epoch {
                    applied: at,
                    cut: at,
                    durable: at,
                    acknowledged: at,
                    ..Epoch::default()
                };
                (position.worker_epoch, epoch)
            })
            .collect();
        Self {
            epochs,
            ..Self::default()
        }
    }

    /// Decide what to do with an event. Nothing advances until
    /// [`Self::consume`], so a failed projection can simply try again.
    pub fn observe(
        &mut self,
        worker_epoch: &str,
        runtime_seq: u64,
        arrival: Arrival,
    ) -> Observation {
        let applied = self
            .epochs
            .get(worker_epoch)
            .map_or(0, |epoch| epoch.applied);
        if runtime_seq > applied {
            let expected = applied + 1;
            if runtime_seq == expected {
                return Observation::Apply(Admitted {
                    worker_epoch: worker_epoch.to_owned(),
                    runtime_seq,
                });
            }
            if arrival == Arrival::Later {
                return Observation::Gap { expected };
            }
            let through = runtime_seq - 1;
            let epoch = self.epochs.entry(worker_epoch.to_owned()).or_default();
            epoch.missing = Some(through);
            return Observation::Missing {
                first: expected,
                through,
            };
        }
        let Some(epoch) = self.epochs.get_mut(worker_epoch) else {
            // Sequence zero is never assigned.
            return Observation::Repeat { durable: false };
        };
        let durable = runtime_seq <= epoch.durable;
        // The worker still holds a durable event, so its acknowledgement was
        // lost. One acknowledgement answers a whole replay, not each event.
        let replay_starts = arrival == Arrival::First
            || epoch
                .repeating
                .is_none_or(|previous| runtime_seq <= previous);
        if durable && replay_starts {
            epoch.acknowledged = epoch.acknowledged.min(runtime_seq.saturating_sub(1));
        }
        epoch.repeating = Some(runtime_seq);
        Observation::Repeat { durable }
    }

    /// Record that a row changed, through a worker event or by the Controller.
    pub fn touch(&mut self, row: u64, source: Option<&Admitted>) {
        let consumed = self.rows.entry(row).or_default();
        let Some(source) = source else {
            return;
        };
        match consumed {
            Some(range) if range.worker_epoch == source.worker_epoch => {
                range.last = source.runtime_seq;
            }
            _ => {
                *consumed = Some(Consumed {
                    worker_epoch: source.worker_epoch.clone(),
                    first: source.runtime_seq,
                    last: source.runtime_seq,
                });
            }
        }
    }

    /// The event is applied, whether or not it touched a row.
    pub fn consume(&mut self, admitted: Admitted) {
        let epoch = self.epochs.entry(admitted.worker_epoch).or_default();
        epoch.applied = epoch.applied.max(admitted.runtime_seq);
        epoch.repeating = None;
        epoch.missing = None;
    }

    /// The event is not applied and never will be. The reason is stored with
    /// the position, so a replay does not bring the event back.
    pub fn discard(&mut self, admitted: Admitted, reason: SkipReason) {
        let seq = admitted.runtime_seq;
        self.skip(&admitted.worker_epoch, seq, seq, reason);
        self.consume(admitted);
    }

    fn skip(&mut self, worker_epoch: &str, first: u64, through: u64, reason: SkipReason) {
        let before = self.skipped.iter_mut().find(|skipped| {
            skipped.worker_epoch == worker_epoch
                && skipped.reason == reason
                && skipped.through + 1 == first
        });
        if let Some(before) = before {
            before.through = through;
            return;
        }
        self.skipped.push(Skipped {
            worker_epoch: worker_epoch.to_owned(),
            first,
            through,
            reason,
        });
    }

    /// The gaps that hold output now, as the last replay reported them.
    pub fn held(&self) -> impl Iterator<Item = Held> {
        self.epochs.iter().filter_map(|(worker_epoch, epoch)| {
            Some(Held {
                worker_epoch: worker_epoch.clone(),
                first: epoch.applied + 1,
                through: epoch.missing?,
            })
        })
    }

    /// Pass the reported gap that ends at `through`, for a stored reason. The
    /// event after it is then admitted when it is offered again. Returns
    /// `false`, and changes nothing, when that gap is not the one reported or
    /// the reason cannot be true.
    pub fn accept_missing(&mut self, worker_epoch: &str, through: u64, reason: SkipReason) -> bool {
        let Some(epoch) = self.epochs.get_mut(worker_epoch) else {
            return false;
        };
        let possible = match reason {
            // With a position of its own, this record did the acknowledging.
            SkipReason::Handover => epoch.applied == 0,
            SkipReason::OwnerAccepted => true,
            SkipReason::Refused | SkipReason::RetriesExhausted => false,
        };
        if epoch.missing != Some(through) || !possible {
            return false;
        }
        let first = epoch.applied + 1;
        epoch.applied = through;
        epoch.missing = None;
        self.skip(worker_epoch, first, through, reason);
        true
    }

    /// Whether a row changed since the last cut.
    #[must_use]
    pub fn is_unsaved(&self, row: u64) -> bool {
        self.rows.contains_key(&row)
    }

    /// The unsaved rows and the events they consumed.
    pub fn unsaved_rows(&self) -> impl Iterator<Item = (u64, Option<&Consumed>)> {
        self.rows
            .iter()
            .map(|(row, consumed)| (*row, consumed.as_ref()))
    }

    /// The rows from `floor` on were deleted with their transcript. Their
    /// events stay consumed.
    pub fn drop_rows_from(&mut self, floor: u64) {
        self.rows.split_off(&floor);
    }

    /// Take everything unsaved. Cuts are committed in the order they were
    /// taken, so D never passes an earlier one. A failed commit is repeated
    /// with the same cut; there is no way to give one back.
    pub fn begin_cut(&mut self) -> Cut {
        let positions: Vec<_> = self
            .epochs
            .iter_mut()
            .filter(|(_, epoch)| epoch.applied > epoch.cut)
            .map(|(worker_epoch, epoch)| {
                epoch.cut = epoch.applied;
                Position {
                    worker_epoch: worker_epoch.clone(),
                    durable: epoch.applied,
                }
            })
            .collect();
        self.outstanding.push_back(positions.clone());
        Cut {
            rows: std::mem::take(&mut self.rows),
            positions,
            skipped: std::mem::take(&mut self.skipped),
        }
    }

    /// The oldest outstanding cut is durable: D moves to its end.
    pub fn settle_cut(&mut self) {
        for position in self.outstanding.pop_front().into_iter().flatten() {
            if let Some(epoch) = self.epochs.get_mut(&position.worker_epoch) {
                epoch.durable = epoch.durable.max(position.durable);
            }
        }
    }

    /// D of one epoch; zero when nothing is stored.
    #[must_use]
    pub fn durable(&self, worker_epoch: &str) -> u64 {
        self.epochs
            .get(worker_epoch)
            .map_or(0, |epoch| epoch.durable)
    }

    /// The acknowledgements to send now, at most one for each epoch. They are
    /// cumulative, so a slow sender only ever needs the newest.
    #[must_use]
    pub fn acks_due(&self) -> Vec<Position> {
        self.epochs
            .iter()
            .filter(|(_, epoch)| epoch.acknowledged < epoch.durable)
            .map(|(worker_epoch, epoch)| Position {
                worker_epoch: worker_epoch.clone(),
                durable: epoch.durable,
            })
            .collect()
    }

    /// An acknowledgement was handed to the connection. If it is lost, the
    /// worker's replay makes it due again.
    pub fn ack_sent(&mut self, worker_epoch: &str, through: u64) {
        if let Some(epoch) = self.epochs.get_mut(worker_epoch) {
            epoch.acknowledged = epoch.acknowledged.max(through.min(epoch.durable));
        }
    }
}
