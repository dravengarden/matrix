//! Output that a moved session does not take for now.
//!
//! While the ledger takes no commits, projected rows would pile up until they
//! have to be dropped, and then the Hub and the ledger differ for good. So a
//! session stops before that: it leaves further worker events with the Machine,
//! neither projected nor acknowledged, and is paused.
//!
//! The pause ends by itself. Once the store queue has written everything of the
//! session, the Machine is asked to send the missed events again. A Machine that
//! does not know the request sends them with its next connection. Until all of
//! them were taken the owner sees why nothing happens, and no prompt leaves the
//! queue.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use tokio::time::Instant;

use super::moved_output::Moved;
use super::{Hub, Status, StoreAckRx};

/// What one session, and all together, may have projected but not stored. The
/// limits of the store queue's lane are higher, so it never drops a row for
/// this.
const EVENTS: usize = 1_024;
const BYTES: usize = 4 * 1024 * 1024;
const ALL_BYTES: usize = 16 * 1024 * 1024;
/// An event that is not stored for so long means an outage.
const OUTAGE: Duration = Duration::from_secs(30);
/// Between two requests, doubled each time up to 16 times this.
const ASK_AGAIN: Duration = Duration::from_secs(15);
/// Nothing came after so many requests in a row: a worker that was replaced or
/// ended for good is given up, and one that the Machine does not list.
const GONE: u32 = 1;
const UNLISTED: u32 = 3;

pub const OUTPUT_NOT_STORED: &str = "New output of this session cannot be stored right now. \
     The Machine keeps it, and nothing is sent until it is stored.";
pub const OUTPUT_NOT_REPEATED: &str = "The Machine has yet to send output again that could not be \
     stored before. It does so with its next connection at the latest. \
     Nothing is sent until then.";
/// A line of the transcript.
pub const OUTPUT_LOST: &str = "The worker ended before its last output could be stored, and that \
     output is lost. Its last turn may have finished or not. \
     No message is sent a second time by itself.";

struct Projected {
    worker_epoch: String,
    runtime_seq: u64,
    bytes: usize,
    since: Instant,
}

/// Worker events that are projected and not stored.
#[derive(Default)]
pub(super) struct Backlog {
    events: VecDeque<Projected>,
    bytes: usize,
}

impl Backlog {
    fn has_room(&self, bytes: usize, others: usize) -> bool {
        // One event of any size fits.
        let own = self.bytes.saturating_add(bytes);
        self.events.is_empty()
            || (self.events.len() < EVENTS
                && own <= BYTES
                && own.saturating_add(others) <= ALL_BYTES)
    }

    fn is_stuck(&self, now: Instant) -> bool {
        let oldest = self.events.front();
        oldest.is_some_and(|one| now.duration_since(one.since) >= OUTAGE)
    }

    pub(super) fn stored(&mut self, worker_epoch: &str, runtime_seq: u64) {
        self.events
            .retain(|one| one.worker_epoch != worker_epoch || one.runtime_seq > runtime_seq);
        self.bytes = self.events.iter().map(|one| one.bytes).sum();
    }
}

/// What was left with the Machine of one worker.
#[derive(Default)]
struct Missed {
    last: u64,
    /// Requests in a row for which the Machine had no such worker.
    in_vain: u32,
}

#[derive(Default)]
pub(super) struct Pause {
    missed: BTreeMap<String, Missed>,
    /// Whether everything projected was stored since the pause began.
    stored: bool,
    /// Answers whether it is.
    barrier: Option<StoreAckRx>,
    asked: Option<Instant>,
    requests: u32,
}

impl Pause {
    fn miss(&mut self, worker_epoch: &str, runtime_seq: u64) {
        let missed = self.missed.entry(worker_epoch.to_owned()).or_default();
        missed.last = missed.last.max(runtime_seq);
        missed.in_vain = 0;
    }

    fn is_due(&self, now: Instant) -> bool {
        let delay = ASK_AGAIN * (1 << self.requests.saturating_sub(1).min(4));
        self.asked
            .is_none_or(|asked| now.duration_since(asked) >= delay)
    }
}

/// What to do with the next worker event of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    Take,
    /// Too much waits for the writer or the ledger. A moment may be enough.
    Full,
    /// The Machine keeps it.
    Later,
    /// Events before it are missing, and nobody left them out.
    Gap,
}

/// What the Machine says about a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Worker {
    /// It may still have its events, also when its agent has ended: a worker
    /// stays until all of them were acknowledged.
    Keeps,
    /// Its process ended, or another one took its place.
    Gone,
    /// The Machine does not list the session.
    Unlisted,
}

impl Hub {
    /// Whether to project a new event. `seen` is the worker's last one that
    /// was.
    pub(crate) fn offer_output(
        &self,
        session_id: &str,
        worker_epoch: &str,
        runtime_seq: u64,
        seen: Option<u64>,
        bytes: usize,
    ) -> Offer {
        let follows = seen.is_none_or(|seen| runtime_seq <= seen.saturating_add(1));
        // A replay comes faster than the store writer takes rows.
        let store = self.inner.store_tx.as_ref();
        let headroom = store.is_none_or(|store| store.has_headroom(bytes));
        {
            let mut moved = self.inner.moved.lock();
            let all: usize = moved.values().map(|one| one.backlog.bytes).sum();
            let Some(one) = moved.get_mut(session_id) else {
                return Offer::Take;
            };
            let room = headroom && one.backlog.has_room(bytes, all - one.backlog.bytes);
            if let Some(pause) = &mut one.pause {
                if !pause.stored || !follows {
                    pause.miss(worker_epoch, runtime_seq);
                    return Offer::Later;
                }
            } else if !follows {
                return Offer::Gap;
            }
            if !one.backlog.is_stuck(Instant::now()) {
                return if room { Offer::Take } else { Offer::Full };
            }
        }
        self.pause_output(session_id, worker_epoch, runtime_seq);
        Offer::Later
    }

    /// Leave this event and those after it with the Machine.
    pub(crate) fn pause_output(&self, session_id: &str, worker_epoch: &str, runtime_seq: u64) {
        let paused = self.with_moved(session_id, |one| {
            let pause = one.pause.get_or_insert_default();
            if pause.stored {
                // The Machine did answer, only with more than fits.
                pause.requests = 0;
            }
            (pause.stored, pause.barrier) = (false, None);
            pause.miss(worker_epoch, runtime_seq);
        });
        if paused.is_some() {
            self.show_pause(session_id, OUTPUT_NOT_STORED);
        }
    }

    /// An event was projected, and its rows are on their way to the ledger.
    pub(crate) fn output_taken(
        &self,
        session_id: &str,
        worker_epoch: &str,
        runtime_seq: u64,
        bytes: usize,
    ) {
        self.with_moved(session_id, |one| {
            if one.durable_of(worker_epoch) < runtime_seq {
                one.backlog.bytes = one.backlog.bytes.saturating_add(bytes);
                one.backlog.events.push_back(Projected {
                    worker_epoch: worker_epoch.to_owned(),
                    runtime_seq,
                    bytes,
                    since: Instant::now(),
                });
            }
            if let Some(pause) = &mut one.pause {
                pause
                    .missed
                    .retain(|epoch, missed| epoch != worker_epoch || missed.last > runtime_seq);
                if pause.stored && pause.missed.is_empty() {
                    one.pause = None;
                    tracing::info!(session = %session_id, "the missed output of a moved session is here");
                }
            }
        });
    }

    #[must_use]
    pub fn output_is_paused(&self, session_id: &str) -> bool {
        self.with_moved(session_id, |one| one.pause.is_some()) == Some(true)
    }

    /// Whether its worker may have output that the Controller did not take.
    /// Nothing may stop it by itself then, or that output is lost.
    #[must_use]
    pub fn output_is_behind(&self, session_id: &str) -> bool {
        self.with_moved(session_id, |one| one.held || one.pause.is_some()) == Some(true)
    }

    /// The sessions that are paused, or should be.
    pub(crate) fn sessions_behind(&self) -> Vec<String> {
        let now = Instant::now();
        let moved = self.inner.moved.lock();
        let behind = moved
            .iter()
            .filter(|(_, one)| !one.held && (one.pause.is_some() || one.backlog.is_stuck(now)));
        behind.map(|(id, _)| id.clone()).collect()
    }

    /// Bring a pause forward. The answer is what to request from the Machine
    /// now: the workers whose events are missing.
    pub(crate) fn missed_output(
        &self,
        session_id: &str,
        worker: impl Fn(&str) -> Worker,
    ) -> Vec<String> {
        let begins = self.with_moved(session_id, |one| {
            let begins = one.pause.is_none();
            one.pause.get_or_insert_default();
            begins
        });
        if begins == Some(true) {
            self.show_pause(session_id, OUTPUT_NOT_STORED);
        }
        if !self.pause_is_stored(session_id) {
            return Vec::new();
        }
        let now = Instant::now();
        let mut lost = false;
        let due = self.with_moved(session_id, |one| {
            let pause = one.pause.as_mut()?;
            let due = pause.is_due(now);
            pause.missed.retain(|epoch, missed| {
                // An answer to the last request has had its time once the next
                // one is due.
                let gone = match worker(epoch) {
                    Worker::Keeps => {
                        missed.in_vain = 0;
                        return true;
                    }
                    Worker::Gone => GONE,
                    Worker::Unlisted => UNLISTED,
                };
                if !due || missed.in_vain < gone {
                    missed.in_vain += u32::from(due);
                    return true;
                }
                tracing::error!(session = %session_id, worker_epoch = %epoch, runtime_seq = missed.last, "a worker ended with output that was not stored");
                lost = true;
                false
            });
            if pause.missed.is_empty() {
                return None;
            }
            if !due {
                return Some(Vec::new());
            }
            pause.asked = Some(now);
            pause.requests = pause.requests.saturating_add(1);
            Some(pause.missed.keys().cloned().collect())
        });
        if lost {
            // Before the pause ends, so that no prompt leaves in between. An
            // interrupted session starts none by itself: how the last turn
            // ended was among the lost events.
            let lost = Some(OUTPUT_LOST.to_owned());
            self.set_status(session_id, Status::Interrupted, lost);
        }
        let Some(due) = due.flatten() else {
            self.end_empty_pause(session_id);
            tracing::info!(session = %session_id, "a moved session takes output again");
            return Vec::new();
        };
        self.show_pause(session_id, OUTPUT_NOT_REPEATED);
        due
    }

    fn end_empty_pause(&self, session_id: &str) {
        self.with_moved(session_id, |one| {
            one.pause.take_if(|pause| pause.missed.is_empty());
        });
    }

    /// Whether the queue wrote all that was projected, and applied it.
    fn pause_is_stored(&self, session_id: &str) -> bool {
        let waits = self.with_moved(session_id, |one| {
            let Some(pause) = one.pause.as_mut().filter(|pause| !pause.stored) else {
                return true;
            };
            let Some(barrier) = &mut pause.barrier else {
                return false;
            };
            match barrier.try_recv() {
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return true,
                Ok(Ok(true)) => pause.stored = true,
                // Refused: the ledger still fails.
                _ => pause.barrier = None,
            }
            pause.stored
        });
        if waits == Some(false) {
            let barrier = self.session_store_barrier(session_id);
            self.with_moved(session_id, |one| {
                if let Some(pause) = &mut one.pause {
                    pause.barrier = barrier;
                }
            });
            return false;
        }
        self.with_moved(session_id, |one| {
            one.pause.as_ref().is_some_and(|pause| pause.stored)
        }) == Some(true)
    }

    fn with_moved<T>(&self, session_id: &str, work: impl FnOnce(&mut Moved) -> T) -> Option<T> {
        self.inner.moved.lock().get_mut(session_id).map(work)
    }

    /// Say why nothing happens. The prompts wait until
    /// [`Hub::release_history`], like those of a session without its history.
    fn show_pause(&self, session_id: &str, reason: &'static str) {
        let changed = {
            let mut sessions = self.inner.sessions.lock();
            sessions.get_mut(session_id).is_some_and(|session| {
                session.history_unavailable = true;
                session.output_pause.replace(reason) != Some(reason)
            })
        };
        if changed {
            tracing::warn!(session = %session_id, reason, "a moved session is paused");
            self.broadcast_session(session_id);
        }
    }
}
