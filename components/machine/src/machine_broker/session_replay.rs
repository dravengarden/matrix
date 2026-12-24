//! A Controller asks for the events of one session again.
//!
//! It stops taking a session's events while it cannot store them. A new
//! connection would bring them back, but for every session of the Machine. So
//! the current Controller may send `Frame::Replay`, and the session's worker
//! gets the same replay as after a new connection: it repeats the events that
//! no Controller has acknowledged, and the target calls that still wait, under
//! their old IDs. No prompt is sent, and no other worker hears of it.
//!
//! The Controller asks again when nothing came, so a request that comes too
//! early is dropped without an answer.
//!
//! When the worker is gone, its events are too, and the Controller must not wait
//! for them. The answer then is the session's current snapshot, as after a new
//! connection. Nothing is started or stopped for it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{Broker, Frame, wrap_up};

/// Between two replays of a session.
const GAP: Duration = Duration::from_secs(10);
/// A replay that did not finish until then may be repeated.
const UNFINISHED: Duration = Duration::from_secs(60);

/// The last replay of each session, with the connection of its worker.
#[derive(Default)]
pub(super) struct Replays {
    last: HashMap<String, (u64, Instant)>,
    /// When the Controller was told that a session has no such worker.
    told: HashMap<String, Instant>,
}

impl Replays {
    fn admit(&mut self, session_id: &str, connection: u64, running: bool, now: Instant) -> bool {
        let last = self.last.get(session_id);
        let last = last.filter(|(of, _)| *of == connection).map(|(_, at)| *at);
        let due = match last {
            Some(at) => now.duration_since(at) >= if running { UNFINISHED } else { GAP },
            // The one that runs came with the Controller's connection.
            None => !running,
        };
        if due || last.is_none() {
            (self.last).insert(session_id.to_owned(), (connection, now));
        }
        due
    }

    fn may_tell(&mut self, session_id: &str, now: Instant) -> bool {
        self.told.retain(|_, at| now.duration_since(*at) < GAP);
        let first = !self.told.contains_key(session_id);
        if first {
            self.told.insert(session_id.to_owned(), now);
        }
        first
    }
}

impl Broker {
    /// Whether the worker was asked. The sequence in the frame is not needed:
    /// the broker knows what was acknowledged.
    pub(super) fn replay_session_for_controller(
        &self,
        lease: u64,
        session_id: &str,
        worker_epoch: &str,
        now: Instant,
    ) -> bool {
        let cancelled = self.cancelled_sessions.lock();
        let controller = self.controller.lock();
        if controller.as_ref().is_none_or(|one| one.lease != lease) {
            tracing::warn!(lease, session = %session_id, "ignoring a replay request from a replaced Controller");
            return false;
        }
        let mut workers = self.workers.lock();
        let mut replays = self.session_replays.lock();
        replays.last.retain(|id, _| workers.contains_key(id));
        if cancelled.contains(session_id) {
            return false;
        }
        let worker = workers.get_mut(session_id);
        let Some(worker) = worker.filter(|worker| worker.epoch == worker_epoch) else {
            let tell = replays.may_tell(session_id, now);
            // The snapshot takes these locks again.
            drop((replays, workers, controller, cancelled));
            if tell {
                self.tell_current_snapshot(session_id);
            }
            return false;
        };
        if !worker.welcomed {
            return false;
        }
        let running = worker.replay_gate.is_some();
        let asked = worker.highest_runtime_seq > worker.acked_runtime_seq
            && replays.admit(session_id, worker.connection_id, running, now);
        if asked {
            wrap_up::arm_worker_replay(worker);
            tracing::info!(session = %session_id, "replaying the unacknowledged events of one session");
        }
        asked
    }

    fn tell_current_snapshot(&self, session_id: &str) {
        let mut all = self.snapshots().into_iter();
        let Some(worker) = all.find(|worker| worker.session_id == session_id) else {
            tracing::debug!(session = %session_id, "no such session to replay");
            return;
        };
        tracing::info!(session = %session_id, state = ?worker.state, "the worker to replay is gone");
        let worker = Box::new(worker);
        self.send_controller(Frame::Snapshot { worker });
    }
}

#[cfg(test)]
#[path = "session_replay_tests.rs"]
mod tests;
