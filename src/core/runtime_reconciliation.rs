//! Restart reconciliation of restored Busy turns: a turn without a worker
//! snapshot is reported cut off only after its runtime Machine has had its
//! chance to replay snapshots.
use std::collections::HashMap;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::time::Instant;

use super::rule_inputs::{rule_now, rule_status};
use super::{Envelope, Event, Hub, Session, Status, StoreWrite, WorkerSnapshot};
use crate::matrix_session_rules::{
    Outcome, Rules,
    restart::{self, LastTurn, Verdict},
    settled,
};
use crate::runtime_wire::WorkerState;

mod absent_turns;
pub use absent_turns::{ABSENT_WORKER_DETAIL, BusySession};
mod off_turns;
pub use off_turns::{ACCOUNT_OFF_DETAIL, OffTurn};

fn stop_asked_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        super::settings_keys::SESSION_STOP_ASKED_PREFIX
    )
}

#[cfg(test)]
thread_local! {
    /// What a test does between the look at a turn and the row about it.
    pub(crate) static BEFORE_THE_ROW: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// How long a reported worker may repeat its events before its turn is judged
/// without them. It counts from the first report, also over a lost connection.
pub const REPEAT_LIMIT: Duration = Duration::from_secs(15);

/// A restored turn whose worker is there without it, and may still repeat how
/// the turn ended.
#[derive(Debug)]
pub(super) struct Repeats {
    worker_epoch: String,
    /// The last event that the worker had reported when its Machine connected.
    last_seq: u64,
    since: Instant,
}

/// The restored turns that wait for their worker, and then for its events.
type Waiting = HashMap<String, Option<Repeats>>;

#[derive(Default)]
pub(super) struct Restored {
    pub(super) waiting: Mutex<Waiting>,
    /// Held while a turn is judged: from the look at it to the row about it, and
    /// while its wait begins or its end arrives.
    judging: Mutex<()>,
    off_turns: Mutex<HashMap<String, OffTurn>>,
}

type Decided = Outcome<restart::State, restart::Event, restart::Effect>;

pub const RESTART_DETAIL: &str = "turn cut off by a cowboy restart — it never finished";
/// The restart cut nothing off, but the turn did not finish either. The status
/// stays the same: what waits in the queue must not leave by itself.
const STOPPED_DETAIL: &str =
    "the last turn had stopped before Matrix restarted — it did not finish";

impl Hub {
    /// Store that the session is Exited, if it is. Sent under the lock that
    /// every change of the status takes, so a later one is stored after it.
    /// Returns false if the queue to the store has no room: ask again later.
    #[must_use]
    pub fn store_exited(&self, session_id: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let exited = (sessions.get(session_id)).is_some_and(|s| s.meta.status == Status::Exited);
        let Some(tx) = self.inner.store_tx.as_ref().filter(|_| exited) else {
            return true;
        };
        tx.has_headroom(0)
            && tx.send(StoreWrite::UpdateStatus {
                session_id: session_id.to_owned(),
                status: Status::Exited,
            })
    }
}

/// Whether a restart, what it revealed or a missing worker is given as the reason. The late end of
/// that turn withdraws such an interruption.
fn blames_a_restart(detail: Option<&str>) -> bool {
    matches!(
        detail,
        Some(RESTART_DETAIL | STOPPED_DETAIL | ABSENT_WORKER_DETAIL)
    )
}

/// Restore the Controller status from an observed runtime, otherwise use
/// the persisted lifecycle and its bounded missing-Busy recovery behavior.
pub(super) fn restored_status(
    persisted: Status,
    runtime: Option<&WorkerSnapshot>,
    defer_missing_busy: bool,
) -> Status {
    let worker = runtime.map(|worker| match worker.state {
        WorkerState::Starting => restart::Worker::Starting,
        WorkerState::Running => restart::Worker::Running,
        WorkerState::Busy => restart::Worker::Busy,
        WorkerState::Draining => restart::Worker::Draining {
            turn: worker.current_turn_id.is_some(),
        },
        WorkerState::Exited => restart::Worker::Exited,
        WorkerState::Crashed => restart::Worker::Crashed,
    });
    hub_status(restart::restored_status(
        rule_status(persisted),
        worker,
        defer_missing_busy,
    ))
}

const fn hub_status(status: crate::matrix_session_rules::Status) -> Status {
    use crate::matrix_session_rules::Status as Rule;
    match status {
        Rule::Starting => Status::Starting,
        Rule::Running => Status::Running,
        Rule::Busy => Status::Busy,
        Rule::Exited => Status::Exited,
        Rule::Crashed => Status::Crashed,
        Rule::Interrupted => Status::Interrupted,
    }
}

fn rule_trace(envelope: &Envelope) -> restart::Trace {
    match &envelope.event {
        Event::TurnEnd { stop_reason, .. } => restart::Trace::Ended {
            normally: normal_turn_completion(stop_reason),
        },
        Event::Lifecycle {
            status: Status::Busy,
            ..
        } => restart::Trace::Busy,
        Event::Update { update } => match update["sessionUpdate"].as_str() {
            Some("user_message_chunk") => restart::Trace::Prompt,
            Some(crate::context_rollover::CLEAR_UPDATE) => restart::Trace::Cleared,
            _ => restart::Trace::Other,
        },
        _ => restart::Trace::Other,
    }
}

impl Hub {
    fn restart_state(&self, session_id: &str, status: Status, revision: u64) -> restart::State {
        restart::State {
            awaiting: self.session_runtime_reconciliation_pending(session_id),
            status: rule_status(status),
            revision,
            cut_off: (self.inner.restart_interrupted.lock())
                .get(session_id)
                .copied(),
        }
    }

    /// Decide under the session lock and install all but the status, which
    /// its own transition writes.
    fn settle_restart(&self, id: &str, s: &mut Session, command: restart::Command) -> Decided {
        let before = self.restart_state(id, s.meta.status, s.lifecycle_epoch);
        let decided = settled(restart::Restart::decide(&before, command, rule_now()));
        let after = decided.state;
        s.lifecycle_epoch = after.revision;
        if before.awaiting && !after.awaiting {
            self.inner.runtime_reconciliation.waiting.lock().remove(id);
        }
        if after.cut_off != before.cut_off {
            let mut cut_off = self.inner.restart_interrupted.lock();
            match after.cut_off {
                Some(revision) => cut_off.insert(id.to_owned(), revision),
                None => cut_off.remove(id),
            };
        }
        decided
    }

    /// Whether only a restart ended the session's turn. Read from the stored
    /// history and settings, so a later restart answers the same.
    pub(super) fn cut_off_by_restart(&self, s: &Session) -> bool {
        let newest = s.log.iter().rev().find_map(|entry| match &entry.event {
            Event::Lifecycle { status, detail } => Some((*status, detail.as_deref())),
            _ => None,
        });
        let by = if newest == Some((Status::Interrupted, Some(RESTART_DETAIL))) {
            restart::Interruption::Restart
        } else {
            restart::Interruption::Other
        };
        restart::cut_off(
            rule_status(s.meta.status),
            by,
            self.is_stop_asked(&s.meta.id),
        )
    }

    /// Whether the session is interrupted and a restart is blamed for it.
    pub fn is_reported_cut_off(&self, session_id: &str) -> bool {
        self.is_interrupted_by(session_id, RESTART_DETAIL)
    }

    fn is_interrupted_by(&self, session_id: &str, why: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let log = sessions.get(session_id).map(|session| session.log.iter());
        let newest = log.and_then(|log| {
            log.rev().find_map(|entry| match &entry.event {
                Event::Lifecycle { status, detail } => Some((*status, detail.as_deref())),
                _ => None,
            })
        });
        newest == Some((Status::Interrupted, Some(why)))
    }

    /// Whether somebody asked to stop the turn that was interrupted.
    pub fn is_stop_asked(&self, session_id: &str) -> bool {
        self.setting(&stop_asked_key(session_id)).is_some()
    }

    /// Somebody asks to stop the session's work. Noted before the worker is
    /// told: a restart can come before the worker reports the end, and must
    /// not look like the only thing that ended the turn.
    ///
    /// The stop never waits for this: the write is only queued, and a Store
    /// that is slow, full or gone refuses it at once. Then this process still
    /// knows the stop, and only a restart would forget it.
    ///
    /// It is over ([`Self::forget_stop_asked`]) when that turn ends, a prompt
    /// of a person leaves, a person retries or resumes, or the session starts
    /// again for any other reason.
    pub fn note_stop_asked(&self, session_id: &str) {
        self.tell_actor_stop(session_id);
        let works = matches!(
            self.status(session_id),
            Some(Status::Busy | Status::Starting | Status::Interrupted)
        );
        if works && !self.is_stop_asked(session_id) {
            self.set_setting(stop_asked_key(session_id), serde_json::Value::Bool(true));
        }
    }

    /// See [`Self::note_stop_asked`] for when.
    pub fn forget_stop_asked(&self, session_id: &str) {
        if self.is_stop_asked(session_id) {
            self.set_setting(stop_asked_key(session_id), serde_json::Value::Null);
        }
    }

    /// A Clear takes the history that a restart's judgement would read.
    pub(super) fn restart_history_cleared(&self, session_id: &str, s: &mut Session) {
        self.settle_restart(session_id, s, restart::Command::Cleared);
    }

    /// The restored turn's own end arrived: the revision of the interruption
    /// to withdraw, if a restart reported one.
    pub(super) fn take_restart_interruption(&self, session_id: &str) -> Option<u64> {
        let mut sessions = self.inner.sessions.lock();
        let s = sessions.get_mut(session_id)?;
        let ended = self.settle_restart(session_id, s, restart::Command::TurnEndReplayed);
        ended.effects.into_iter().find_map(|effect| match effect {
            restart::Effect::Resume { revision } => Some(revision),
            _ => None,
        })
    }
}

impl Hub {
    /// Finalize persisted Busy sessions whose detached owner did not reconnect
    /// within the server's bounded grace period. Returns exactly the sessions
    /// newly marked Interrupted for observability.
    pub fn finalize_runtime_reconciliation(&self) -> Vec<String> {
        self.finalize_settled_runtime_reconciliation(|_| true)
    }

    /// Finalize only restored Busy sessions whose runtime Machine has had
    /// its chance to replay worker snapshots (`machine_settled(machine_id)`). A
    /// Machine that is itself restarting can reconnect long after the
    /// Controller's grace; judging its sessions before then reports turns
    /// whose workers survived as cut off. Unsettled sessions stay pending.
    pub fn finalize_settled_runtime_reconciliation(
        &self,
        machine_settled: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let pending: Vec<String> = self
            .inner
            .runtime_reconciliation
            .waiting
            .lock()
            .keys()
            .cloned()
            .collect();
        let mut interrupted = Vec::new();
        for id in pending {
            if self.session_is_cold(&id) || self.is_left_out(&id) {
                // Its history decides whether the turn ended, or its actor.
                continue;
            }
            let machine = |s: &Session| s.meta.machine_id.clone();
            let machine = self.inner.sessions.lock().get(&id).map(machine);
            let settled = machine.is_none_or(|machine| machine_settled(&machine));
            if self.end_wait(&id, settled) {
                interrupted.push(id);
            }
        }
        interrupted
    }

    /// The time to wait for a worker is over if the Machine is `settled`; a
    /// worker that has reported meanwhile gets the time for its events.
    /// Returns whether the session is now interrupted.
    fn end_wait(&self, id: &str, settled: bool) -> bool {
        let _judging = self.inner.runtime_reconciliation.judging.lock();
        if self.awaits_repeats(id) {
            return self.judge_late(id);
        }
        let state = (self.inner.sessions.lock().get(id))
            .map(|s| self.restart_state(id, s.meta.status, s.lifecycle_epoch));
        let Some(state) = state else {
            self.inner.runtime_reconciliation.waiting.lock().remove(id);
            return false;
        };
        let settled = settled || state.status != rule_status(Status::Busy);
        let grace_over = restart::Command::GraceOver { settled };
        let over = restart::Restart::decide(&state, grace_over, rule_now());
        let mut interrupted = false;
        for effect in crate::matrix_session_rules::settled(over).effects {
            match effect {
                restart::Effect::Judge { then, revision } => {
                    let (then, revision) = (hub_status(then), (Status::Busy, revision));
                    interrupted =
                        self.reconcile_missing_turn_at(id, then, revision, RESTART_DETAIL);
                }
                restart::Effect::EndWait => {
                    self.inner.runtime_reconciliation.waiting.lock().remove(id);
                }
                restart::Effect::Resume { .. } => {}
            }
        }
        interrupted
    }

    /// Whether this restored session still awaits its runtime's snapshots.
    #[must_use]
    pub fn session_runtime_reconciliation_pending(&self, session_id: &str) -> bool {
        self.inner
            .runtime_reconciliation
            .waiting
            .lock()
            .contains_key(session_id)
    }

    /// Whether restored Busy sessions still await their Machine's snapshots.
    #[must_use]
    pub fn runtime_reconciliation_pending(&self) -> bool {
        !self.inner.runtime_reconciliation.waiting.lock().is_empty()
    }
}

impl Hub {
    /// Settle a turn that no worker has, by its history. `cut_off` says why it
    /// will not end by itself. Returns whether the session is now interrupted.
    pub(super) fn reconcile_missing_turn_at(
        &self,
        id: &str,
        completed_status: Status,
        revision: (Status, u64),
        cut_off: &str,
    ) -> bool {
        let over = (self.inner.sessions.lock().get(id))
            .map_or(Verdict::CutOff, |session| verdict(session, false));
        self.judge_missing_turn(id, completed_status, revision, (over, cut_off))
    }

    fn judge_missing_turn(
        &self,
        id: &str,
        completed_status: Status,
        revision: (Status, u64),
        (over, cut_off): (Verdict, &str),
    ) -> bool {
        #[cfg(test)]
        if let Some(meanwhile) = BEFORE_THE_ROW.take() {
            meanwhile();
        }
        let detail = match over {
            Verdict::Finished => {
                self.set_status_if_revision(id, Some(revision), completed_status, None);
                return false;
            }
            Verdict::Stopped => STOPPED_DETAIL,
            Verdict::CutOff | Verdict::Wait => cut_off,
        };
        self.record_restart_interruption_at(id, revision, detail)
    }
}

impl Hub {
    /// Decide whether an incoming runtime snapshot may project lifecycle state
    /// into the Hub. A real connected owner atomically settles startup
    /// reconciliation. A broker-only placeholder is ignored while a persisted
    /// Busy turn is still waiting for its owner, so it cannot overwrite Busy
    /// with a speculative Starting/Running state.
    ///
    /// `repeats`: the worker has reported events that did not arrive here.
    pub fn accept_runtime_snapshot(&self, worker: &WorkerSnapshot, repeats: bool) -> bool {
        if !self.accepts_runtime_projection(&worker.session_id)
            || !self.matches_runtime_snapshot_binding(worker)
        {
            return false;
        }
        if !worker.has_connected_owner() {
            return !self.session_runtime_reconciliation_pending(&worker.session_id);
        }
        let has_turn = worker.owns_in_flight_turn();
        let reported = Repeats {
            worker_epoch: worker.worker_epoch.clone(),
            last_seq: worker.last_runtime_seq,
            since: Instant::now(),
        };
        let repeats =
            repeats && matches!(worker.state, WorkerState::Running | WorkerState::Draining);
        let repeats = repeats.then_some(reported);
        let _judging = self.inner.runtime_reconciliation.judging.lock();
        self.worker_seen(&worker.session_id, has_turn, repeats, None);
        true
    }

    /// Judge the restored turn, or wait for the events that `repeats` names.
    /// `ended` is an end that has just arrived; without one the history tells,
    /// which may no longer hold the prompt of a long turn. Returns whether the
    /// session is now interrupted.
    /// The caller holds [`Restored::judging`].
    fn worker_seen(
        &self,
        id: &str,
        has_turn: bool,
        repeats: Option<Repeats>,
        ended: Option<LastTurn>,
    ) -> bool {
        let decided = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(id) else {
                self.inner.runtime_reconciliation.waiting.lock().remove(id);
                return false;
            };
            let wait = !has_turn
                && session.meta.status == Status::Busy
                && verdict(session, repeats.is_some()) == Verdict::Wait
                && repeats.is_some_and(|repeats| self.wait_for_repeats(id, repeats));
            let seen = restart::Command::WorkerSeen { has_turn, wait };
            self.settle_restart(id, session, seen)
        };
        if decided.events.contains(&restart::Event::TurnKept) {
            tracing::info!(session = %id, "detached worker adopted restored in-flight turn");
        }
        let mut interrupted = false;
        for effect in decided.effects {
            if let restart::Effect::Judge { then, revision } = effect {
                let (then, revision) = (hub_status(then), (Status::Busy, revision));
                interrupted = if let Some(ended) = ended {
                    let over = (restart::verdict(ended, false), RESTART_DETAIL);
                    self.judge_missing_turn(id, then, revision, over)
                } else {
                    self.reconcile_missing_turn_at(id, then, revision, RESTART_DETAIL)
                };
            }
        }
        if interrupted {
            tracing::warn!(session = %id, "detached worker reconnected without the restored turn");
        }
        interrupted
    }

    /// Whether the time for them is not over yet.
    fn wait_for_repeats(&self, id: &str, mut repeats: Repeats) -> bool {
        let mut waiting = self.inner.runtime_reconciliation.waiting.lock();
        let Some(slot) = waiting.get_mut(id) else {
            return false;
        };
        if let Some(before) = slot {
            repeats.since = before.since;
        }
        let waits = repeats.since.elapsed() < REPEAT_LIMIT;
        *slot = Some(repeats);
        waits
    }

    /// Whether the session's turn is judged only after its worker repeated its
    /// events. Until then its slot stays taken.
    #[must_use]
    pub fn awaits_repeats(&self, id: &str) -> bool {
        matches!(
            self.inner.runtime_reconciliation.waiting.lock().get(id),
            Some(Some(_))
        )
    }

    /// The worker's events up to this one are in the history.
    pub fn repeated_up_to(&self, id: &str, worker_epoch: &str, seq: u64) {
        if !self.awaits_repeats(id) {
            return;
        }
        let _judging = self.inner.runtime_reconciliation.judging.lock();
        let all = matches!(
            self.inner.runtime_reconciliation.waiting.lock().get(id),
            Some(Some(repeats)) if repeats.worker_epoch == worker_epoch && repeats.last_seq <= seq
        );
        if all {
            self.worker_seen(id, false, None, None);
        }
    }

    /// Judge the turn without the missing events once their time is over.
    /// Returns whether the session is now interrupted.
    pub fn end_late_repeats(&self, id: &str) -> bool {
        let _judging = self.inner.runtime_reconciliation.judging.lock();
        self.judge_late(id)
    }

    fn judge_late(&self, id: &str) -> bool {
        let late = matches!(
            self.inner.runtime_reconciliation.waiting.lock().get(id),
            Some(Some(repeats)) if repeats.since.elapsed() >= REPEAT_LIMIT
        );
        late && self.worker_seen(id, false, None, None)
    }

    /// The restored turn's own end arrived.
    pub fn restored_turn_ended(&self, id: &str, normal: bool) {
        let _judging = self.inner.runtime_reconciliation.judging.lock();
        if self.awaits_repeats(id) {
            let ended = if normal {
                LastTurn::Finished
            } else {
                LastTurn::Stopped
            };
            self.worker_seen(id, false, None, Some(ended));
        } else if normal {
            self.settle_restart_interruption(id);
        } else if self.is_reported_cut_off(id) {
            // Nothing cut it off: it had stopped, and may only be followed by
            // what a person sends.
            let revision = self.status_revision(id);
            if let Some(revision) = revision.filter(|(status, _)| *status == Status::Interrupted) {
                self.record_restart_interruption_at(id, revision, STOPPED_DETAIL);
            }
        }
    }
}

fn verdict(session: &Session, repeats: bool) -> Verdict {
    restart::verdict(
        restart::last_turn(session.log.iter().map(rule_trace)),
        repeats,
    )
}

pub(crate) fn normal_turn_completion(reason: &str) -> bool {
    restart::ended_normally(reason)
}

impl Hub {
    /// `s` still has the status it leaves.
    pub(super) fn advance_restart_epoch(
        &self,
        session_id: &str,
        s: &mut super::Session,
        status: Status,
        detail: Option<&str>,
    ) {
        let changed = restart::Command::StatusChanged {
            to: rule_status(status),
            by_restart: blames_a_restart(detail),
        };
        if status != Status::Busy && self.awaits_repeats(session_id) {
            // What comes next is another turn.
            self.inner
                .runtime_reconciliation
                .waiting
                .lock()
                .remove(session_id);
        }
        self.settle_restart(session_id, s, changed);
        if status == Status::Starting && s.meta.status != Status::Starting {
            self.forget_stop_asked(session_id);
        }
    }
}

#[cfg(test)]
#[test]
fn agent_switch_after_a_completed_turn_is_not_an_interruption() {
    use super::Envelope;
    use super::runtime_reconciliation_tests::restored_busy;
    let hub = Hub::new();
    let mut row = restored_busy("switched");
    row.log = vec![
        Envelope {
            session_id: "switched".into(),
            seq: 0,
            cmid: None,
            event: Event::Update {
                update: serde_json::json!({"sessionUpdate":"user_message_chunk"}),
            },
        },
        Envelope {
            session_id: "switched".into(),
            seq: 1,
            cmid: None,
            event: Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        },
        Envelope {
            session_id: "switched".into(),
            seq: 2,
            cmid: None,
            event: Event::Update {
                update: serde_json::json!({"sessionUpdate":crate::context_rollover::AGENT_SWITCH_UPDATE}),
            },
        },
    ];
    row.next_seq = 3;
    row.event_count = 3;
    hub.restore_reconciling_runtime(vec![row]);
    let revision = {
        let sessions = hub.inner.sessions.lock();
        let s = &sessions["switched"];
        (s.meta.status, s.lifecycle_epoch)
    };
    assert!(!hub.reconcile_missing_turn_at("switched", Status::Running, revision, RESTART_DETAIL));
}
