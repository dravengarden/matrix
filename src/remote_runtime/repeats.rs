//! A Machine that connects reports its idle workers first, and then repeats the
//! events that no Controller acknowledged. The end of a turn can be among them.

use std::collections::HashMap;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::time::Instant;

use super::{RemoteRuntime, Shared, WorkerSnapshot};
use crate::core::HandoffOwner;
use crate::runtime_wire::WorkerState;

/// How long an idle worker has to send nothing until it counts as having repeated
/// everything. The Machine asks it for that as soon as this Controller connects.
const QUIET: Duration = Duration::from_secs(60);

/// The idle workers that may still repeat something, by session: which one it is, its last
/// event, and since when it has been quiet. Only sessions that somebody asks about.
#[derive(Default)]
pub(super) struct Quiet(Mutex<HashMap<String, (String, u64, Instant)>>);

impl Quiet {
    /// Whether this worker, which is idle, has been quiet for long enough. The time begins
    /// with the first question, and again with another worker or event.
    fn long_enough(&self, worker: &WorkerSnapshot) -> bool {
        let now = Instant::now();
        let mut quiet = self.0.lock();
        let (epoch, last) = (&worker.worker_epoch, worker.last_runtime_seq);
        match quiet.get(&worker.session_id) {
            Some((of, seq, since)) if of == epoch && *seq == last => {
                now.duration_since(*since) >= QUIET
            }
            _ => {
                quiet.insert(worker.session_id.clone(), (epoch.clone(), last, now));
                false
            }
        }
    }

    /// An event of the session arrived, its worker is not idle, or its report is missing.
    pub(super) fn heard(&self, session: &str) {
        self.0.lock().remove(session);
    }

    pub(super) fn disconnected(&self) {
        self.0.lock().clear();
    }
}

/// Whether nothing is on its way in this worker, so that it has no reason to be silent
/// about something.
fn is_idle(worker: &WorkerSnapshot) -> bool {
    let rests = matches!(
        worker.state,
        WorkerState::Running | WorkerState::Exited | WorkerState::Crashed
    );
    rests
        && worker.current_turn_id.is_none()
        && worker.pending_prompt_count == 0
        && !worker.crashed_drain_active
        && !worker.native_cycle_active
}

/// Whether the worker has reported events that are not here yet. Which of them
/// were acknowledged is unknown after a restart, unless the ledger has them.
pub(super) fn pending(shared: &Shared, worker: &WorkerSnapshot) -> bool {
    let key = (worker.session_id.clone(), worker.worker_epoch.clone());
    let seen = shared.highwaters.lock().get(&key);
    let seen = seen.unwrap_or_else(|| shared.hub.durable_output(&key.0, &key.1));
    worker.last_runtime_seq > seen
}

/// Nothing else ends the wait of a worker that never repeats its last event.
pub(super) fn judge_in_time(shared: &Shared, session: &str) {
    if !shared.hub.awaits_repeats(session) {
        return;
    }
    let (hub, session) = (shared.hub.clone(), session.to_owned());
    tokio::spawn(async move {
        tokio::time::sleep(crate::core::REPEAT_LIMIT).await;
        hub.end_late_repeats(&session);
    });
}

impl RemoteRuntime {
    /// Who can still tell about a prompt of this session that left on an earlier connection.
    /// The reason says why nobody can know yet. The Machine has to report its worker, and
    /// everything that the worker reports has to be here. No time ends that, with one
    /// exception: after a restart nobody knows what was acknowledged before, and an idle
    /// worker without anything to repeat says nothing. After a while it counts as done.
    /// What other sessions wait for does not count.
    pub fn owner_after_repeats(&self, session: &str) -> Result<HandoffOwner, &'static str> {
        let quiet = &self.shared.interrupted_reloads.quiet;
        let worker = match self.reported(session) {
            Ok(Some(worker)) => worker,
            Ok(None) => return Ok(HandoffOwner::Gone),
            Err(why) => {
                quiet.heard(session);
                return Err(why);
            }
        };
        if !pending(&self.shared, &worker) {
            return Ok(HandoffOwner::Reported(Box::new(worker)));
        }
        if !is_idle(&worker) {
            quiet.heard(session);
        } else if quiet.long_enough(&worker) {
            return Ok(HandoffOwner::Reported(Box::new(worker)));
        }
        Err("its worker repeats what it did")
    }

    /// The worker of the session, None if the Machine has none, or what of its report is
    /// missing.
    fn reported(&self, session: &str) -> Result<Option<WorkerSnapshot>, &'static str> {
        let shared = &self.shared;
        if !self.connected() {
            return Err("the Machine is not connected");
        }
        if shared.hub.misses_output(session) {
            return Err("output of its worker is missing");
        }
        let unknown = "the Machine has not told which workers it has";
        let Some(worker) = self.worker_snapshot(session) else {
            let none = self.reports_no_worker(session);
            return if none { Ok(None) } else { Err(unknown) };
        };
        let inventory = &shared.inventory_seen;
        if !inventory.load(std::sync::atomic::Ordering::Acquire) {
            return Err(unknown);
        }
        if shared.pending_inventory.lock().contains_key(session)
            || shared.pending_worker_events.lock().contains_key(session)
        {
            return Err("its worker repeats what it did");
        }
        Ok(Some(worker))
    }

    /// As if the idle workers had been quiet for so much longer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn age_quiet_workers(&self, by: Duration) {
        for (_, _, since) in self.shared.interrupted_reloads.quiet.0.lock().values_mut() {
            *since = since.checked_sub(by).unwrap();
        }
    }

    /// Whether this connection has the command itself. Its prompt is recorded here before
    /// anything can see its stored record, and stays until its end is known, or the end of
    /// the worker that had accepted it.
    pub(super) fn carries(&self, session: &str, command: &str) -> bool {
        self.shared.pending.lock().contains_key(command)
            || self.shared.in_flight_prompts.lock().carries(command)
                && !self.shared.hub.is_left(session, command)
    }
}
