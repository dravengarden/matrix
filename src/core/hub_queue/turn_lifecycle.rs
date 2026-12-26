//! Feeds [`stop`] and [`flight`]: how the worker last stopped, and the ends of
//! its turns.

use super::*;
use crate::matrix_session_rules::{Never, Outcome, Rules, restart, session::Command};

/// Why the worker says it stopped, from the lifecycle detail it reported.
fn stop_reason(detail: Option<&str>) -> stop::Reason {
    match detail {
        Some("hibernated") => stop::Reason::Hibernated,
        Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL) => stop::Reason::CleanRecycle,
        _ => stop::Reason::Other,
    }
}

impl Hub {
    /// Restore how the worker last stopped, before `meta` is moved.
    pub(in crate::core) fn restored_exit_flags(
        &self,
        id: &str,
        status: Status,
        log: &[Envelope],
    ) -> stop::State {
        let stored = |prefix: &str| {
            self.setting(&format!("{prefix}{id}"))
                .as_ref()
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        };
        let last_stop = log.iter().rev().find_map(|env| match &env.event {
            Event::Lifecycle { status, detail } => {
                Some((rule_status(*status), stop_reason(detail.as_deref())))
            }
            _ => None,
        });
        stop::State::restored(
            rule_status(status),
            stored(settings_keys::SESSION_HIBERNATED_PREFIX),
            stored(settings_keys::SESSION_FAILURE_HOLD_PREFIX),
            last_stop,
        )
    }

    /// Decide what a status transition means for reviving queued work.
    /// `None` when it is a clean stop that must not erase an earlier failure:
    /// repeated snapshots or Controller restarts never turn a crash into a
    /// recycle that revives work by itself.
    pub(in crate::core) fn stop_after(
        s: &Session,
        was: Status,
        status: Status,
        detail: Option<&str>,
    ) -> Option<Outcome<stop::State, stop::Event, Never>> {
        let changed = stop::StatusChanged {
            from: rule_status(was),
            to: rule_status(status),
            reason: Self::reason_to_stop(s, was, detail),
        };
        stop::Stop::decide(&s.exit_flags, changed, rule_now()).ok()
    }

    fn reason_to_stop(s: &Session, was: Status, detail: Option<&str>) -> stop::Reason {
        let mut reason = stop_reason(detail);
        // Putting a worker to sleep that was kept after a failed turn is no
        // more than a clean recycle: the failure stays, and nothing queued
        // later starts the worker by itself.
        if reason == stop::Reason::Hibernated
            && s.exit_flags.failed
            && matches!(was, Status::Crashed | Status::Exited)
            && crate::core::context_rollover::sleeps_after_failure(&s.meta.provider)
        {
            reason = stop::Reason::CleanRecycle;
        }
        reason
    }

    /// What the actor of a session hears of a change of its status. Call it
    /// before the change.
    pub(in crate::core) fn status_report(
        s: &Session,
        was: Status,
        status: Status,
        detail: Option<&str>,
    ) -> Command {
        Command::StatusChanged {
            to: rule_status(status),
            reason: Self::reason_to_stop(s, was, detail),
            by_restart: detail == Some(crate::core::RESTART_DETAIL),
        }
    }

    /// Install and store a decided stop. Returns whether queued work may start
    /// the worker again.
    pub(in crate::core) fn settle_stop(
        &self,
        session_id: &str,
        s: &mut Session,
        decided: Outcome<stop::State, stop::Event, Never>,
    ) -> bool {
        s.exit_flags = decided.state;
        for event in decided.events {
            if event == stop::Event::Failed(false) {
                self.automatic_restart_started(session_id);
            }
            let (prefix, on) = match event {
                stop::Event::Hibernated(on) => (settings_keys::SESSION_HIBERNATED_PREFIX, on),
                stop::Event::Failed(on) => (settings_keys::SESSION_FAILURE_HOLD_PREFIX, on),
            };
            let value = if on {
                serde_json::Value::Bool(true)
            } else {
                serde_json::Value::Null
            };
            self.set_setting(format!("{prefix}{session_id}"), value);
        }
        s.exit_flags.may_revive()
    }

    /// A clean stop that leaves the earlier failure on record still ends the
    /// turn. Returns whether anything visible changed.
    pub(in crate::core) fn stopped_after_failure(s: &mut Session) -> bool {
        Self::settle_flight(s, flight::Command::StoppedAfterFailure);
        let changed = s.reset_worker_background(true) || s.meta.recoverable_live_worker;
        s.meta.recoverable_live_worker = false;
        changed
    }

    /// Adopt an existing worker-owned accepted prompt (e.g. after Controller
    /// restart when a reconnect snapshot reports `pending_prompt_count > 0` or
    /// `current_turn_id.is_some()`) so projecting `Status::Running` cannot
    /// dispatch a follow-up ahead of the prompt already waiting on the worker (R5-H5).
    pub fn adopt_worker_pending_prompt(&self, session_id: &str) {
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return;
        };
        let held = s.in_flight;
        Self::settle_flight(s, flight::Command::WorkerHoldsPrompt);
        if !held {
            self.actor_takes_slot(session_id, s.in_flight_epoch, None);
            self.tell_actor(session_id, Command::WorkerHoldsPrompt);
        }
    }

    /// Record the turn id of a newly started turn and arm its completion latch.
    pub fn note_turn_started(&self, session_id: &str, turn_id: &str) {
        if let Some(s) = self.inner.sessions.lock().get_mut(session_id) {
            let turn = turn_id.to_owned();
            let started = Command::TurnStarted { turn: turn.clone() };
            Self::settle_flight(s, flight::Command::TurnStarted { turn });
            self.tell_actor(session_id, started);
        }
    }

    /// Synchronize the Hub's tracked active turn id from an authoritative worker snapshot.
    pub fn sync_active_turn_id(&self, session_id: &str, turn_id: Option<&str>) {
        if let Some(s) = self.inner.sessions.lock().get_mut(session_id) {
            let turn = turn_id.map(str::to_owned);
            if s.active_turn_id != turn {
                let turn = turn.clone();
                self.tell_actor(session_id, Command::TurnObserved { turn });
            }
            Self::settle_flight(s, flight::Command::TurnObserved { turn });
        }
    }

    /// True when `turn_id` matches the active turn or no active turn id is tracked.
    #[must_use]
    pub fn is_current_or_untracked_turn(&self, session_id: &str, turn_id: &str) -> bool {
        self.inner.sessions.lock().get(session_id).is_some_and(|s| {
            s.active_turn_id
                .as_deref()
                .is_none_or(|active| active == turn_id)
        })
    }

    /// Complete one agent turn and release at most one dispatch guard.
    pub fn complete_turn(&self, session_id: &str) {
        self.complete_turn_for(session_id, None);
    }

    /// Complete the active turn only when `turn_id` matches (or is `None` /
    /// untracked), ignoring late `TurnEnded` notifications from an already
    /// superseded turn.
    pub fn complete_turn_for(&self, session_id: &str, turn_id: Option<&str>) {
        self.end_turn(session_id, turn_id, false);
    }

    /// The same, and whether the agent finished the turn: that lifts the hold
    /// on automatic prompts, whichever turn it was.
    pub fn end_turn(&self, session_id: &str, turn_id: Option<&str>, normal: bool) {
        self.free_slot_after(session_id, turn_id, normal);
        if normal {
            self.lift_hold(session_id);
        }
    }

    fn free_slot_after(&self, session_id: &str, turn_id: Option<&str>, normal: bool) {
        let (first_completion, cleared_handoff) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let turn = turn_id.map(str::to_owned);
            let ended = turn.clone();
            self.tell_actor(
                session_id,
                Command::TurnEnded {
                    turn: ended,
                    normal,
                },
            );
            let Some(over) = Self::settle_flight(s, flight::Command::TurnEnded { turn }) else {
                return;
            };
            if restart::ends_stop(rule_status(s.meta.status), normal) {
                self.forget_stop_asked(session_id);
            }
            if over.freed {
                self.tell_actor_over(session_id, s.in_flight_epoch);
            }
            (over.freed, over.copy_expired)
        };
        if cleared_handoff {
            self.emit_pending(session_id);
        }
        if first_completion {
            self.try_drain(session_id);
        }
    }

    /// Reconcile an authoritative runtime snapshot that says the worker is idle.
    pub fn reconcile_runtime_idle(&self, session_id: &str, expected_epoch: u64) {
        let released = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let status = rule_status(s.meta.status);
            let epoch = expected_epoch;
            let idle = Self::settle_flight(s, flight::Command::WorkerIdle { status, epoch });
            if idle.is_some() {
                self.tell_actor_over(session_id, epoch);
            }
            idle.is_some()
        };
        if released {
            tracing::warn!(
                session = %session_id,
                "authoritative idle runtime snapshot released stale in-flight guard"
            );
            self.try_drain(session_id);
        }
    }

    /// Project a worker lifecycle into the Hub. An idle Running snapshot must
    /// not hide a restart-interruption that just recorded the lost prompt, nor
    /// free the slot of a turn whose end may still be repeated.
    pub fn project_runtime_status(&self, session_id: &str, status: Status, detail: Option<String>) {
        if self.stays_off(session_id, status) {
            return;
        }
        let revision = self.status_revision(session_id);
        if status == Status::Running
            && (revision.is_some_and(|(status, _)| status == Status::Interrupted)
                || self.awaits_repeats(session_id))
        {
            return;
        }
        if status == Status::Crashed
            && self.status(session_id) == Some(Status::Crashed)
            && match detail.as_deref() {
                None => !self
                    .latest_crash_detail(session_id)
                    .as_deref()
                    .is_some_and(matrix_store::account_controls::is_step_failure),
                Some(detail) => self.latest_crash_detail(session_id).as_deref() == Some(detail),
            }
        {
            return;
        }
        self.set_status_if_revision(session_id, revision, status, detail);
    }

    pub fn project_streamed_runtime_status(
        &self,
        session_id: &str,
        status: Status,
        detail: Option<String>,
    ) {
        if status == Status::Running || self.stays_off(session_id, status) {
            self.project_runtime_status(session_id, status, detail);
        } else {
            self.set_status(session_id, status, detail);
        }
    }

    pub(in crate::core) fn record_restart_interruption(&self, session_id: &str) {
        if let Some(revision) = self.status_revision(session_id) {
            let detail = crate::core::runtime_reconciliation::RESTART_DETAIL;
            self.record_restart_interruption_at(session_id, revision, detail);
        }
    }

    pub(in crate::core) fn record_restart_interruption_at(
        &self,
        session_id: &str,
        revision: (Status, u64),
        detail: &str,
    ) -> bool {
        self.set_status_if_revision(
            session_id,
            Some(revision),
            Status::Interrupted,
            Some(detail.to_owned()),
        )
    }

    /// Undo a restart interruption when the restored turn's own end replays.
    pub fn settle_restart_interruption(&self, session_id: &str) {
        if let Some(epoch) = self.take_restart_interruption(session_id) {
            self.set_status_if_revision(
                session_id,
                Some((Status::Interrupted, epoch)),
                Status::Running,
                None,
            );
        }
    }
}
