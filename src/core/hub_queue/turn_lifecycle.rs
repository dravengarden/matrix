//! Per-session exit/revive flags (`hibernated`, `clean_recycled`,
//! `failure_hold`) and active-turn completion fencing.

use super::*;

/// Durable/derived exit-edge flags controlling whether a stopped session may
/// auto-revive queued work on clean recycle or unpause.
#[derive(Default, Clone, Copy, Debug)]
pub(in crate::core) struct ExitFlags {
    pub(in crate::core) hibernated: bool,
    pub(in crate::core) clean_recycled: bool,
    pub(in crate::core) failure_hold: bool,
}

impl ExitFlags {
    pub(in crate::core) fn allows_exited_revive(self) -> bool {
        self.hibernated || self.clean_recycled
    }
}

impl Hub {
    /// Restore `(hibernated, clean_recycled, failure_hold)` for a persisted
    /// session before `meta` is moved.
    pub(in crate::core) fn restored_exit_flags(
        &self,
        id: &str,
        status: Status,
        log: &[Envelope],
    ) -> ExitFlags {
        let hibernated = context_rollover::restored_hibernated(self, id, status, log);
        let failure_hold = status == Status::Crashed
            || self
                .setting(&format!(
                    "{}{id}",
                    settings_keys::SESSION_FAILURE_HOLD_PREFIX
                ))
                .as_ref()
                .and_then(serde_json::Value::as_bool)
                == Some(true);
        let clean_recycled = !failure_hold
            && status == Status::Exited
            && log.iter().rev().find_map(|env| match &env.event {
                Event::Lifecycle { status, detail } => Some((*status, detail.as_deref())),
                _ => None,
            }) == Some((
                Status::Exited,
                Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL),
            ));
        ExitFlags {
            hibernated,
            clean_recycled,
            failure_hold,
        }
    }

    /// Update `hibernated`, `failure_hold`, and `clean_recycled` flags on a
    /// status transition and return whether this exit edge is eligible to
    /// auto-revive unpaused queued work (never reviving out of `Status::Crashed`
    /// or across a durable failure hold).
    pub(in crate::core) fn update_exit_revive_flags(
        &self,
        session_id: &str,
        s: &mut Session,
        was: Status,
        status: Status,
        detail: Option<&str>,
    ) -> bool {
        let next_hibernated = status == Status::Exited && detail == Some("hibernated");
        if s.exit_flags.hibernated != next_hibernated {
            s.exit_flags.hibernated = next_hibernated;
            self.set_setting(
                format!("{}{session_id}", settings_keys::SESSION_HIBERNATED_PREFIX),
                if next_hibernated {
                    serde_json::Value::Bool(true)
                } else {
                    serde_json::Value::Null
                },
            );
        }
        let next_failure_hold = match status {
            Status::Crashed => true,
            Status::Starting | Status::Busy => false,
            Status::Running | Status::Exited | Status::Interrupted => s.exit_flags.failure_hold,
        };
        if s.exit_flags.failure_hold != next_failure_hold {
            s.exit_flags.failure_hold = next_failure_hold;
            self.set_setting(
                format!("{}{session_id}", settings_keys::SESSION_FAILURE_HOLD_PREFIX),
                if next_failure_hold {
                    serde_json::Value::Bool(true)
                } else {
                    serde_json::Value::Null
                },
            );
        }
        let next_clean_recycled = status == Status::Exited
            && detail == Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL)
            && !next_failure_hold
            && was != Status::Crashed;
        s.exit_flags.clean_recycled = next_clean_recycled;
        next_hibernated || next_clean_recycled
    }

    /// Suppress a clean-recycle `Exited` transition while a failure/refusal
    /// hold is active so repeated snapshots or Controller restarts never erase
    /// `Status::Crashed` or emit a clean-recycle marker that auto-revives work.
    pub(in crate::core) fn suppress_clean_recycle_under_failure_hold(
        s: &mut Session,
        was: Status,
        status: Status,
        detail: Option<&str>,
    ) -> Option<bool> {
        if !(s.exit_flags.failure_hold || was == Status::Crashed)
            || status != Status::Exited
            || detail != Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL)
        {
            return None;
        }
        if s.dispatch_pending.is_none() {
            s.in_flight = false;
            s.dispatch_pending = None;
            s.active_turn_compacting = false;
            s.active_turn_id = None;
            s.turn_completion_latched = true;
        }
        let changed = s.reset_worker_background(true) || s.meta.recoverable_live_worker;
        s.meta.recoverable_live_worker = false;
        s.exit_flags.clean_recycled = false;
        Some(changed)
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
        if !s.in_flight {
            s.in_flight_epoch = s.in_flight_epoch.wrapping_add(1);
            s.in_flight = true;
            s.turn_completion_latched = false;
        }
    }

    /// Record the turn id of a newly started turn and arm its completion latch.
    pub fn note_turn_started(&self, session_id: &str, turn_id: &str) {
        if let Some(s) = self.inner.sessions.lock().get_mut(session_id) {
            if s.active_turn_id.as_deref() != Some(turn_id) {
                // A repeated Busy phase can be coalesced in the transcript,
                // but a different turn never inherits an echo authorization.
                s.active_echo = None;
            }
            s.active_turn_id = Some(turn_id.to_owned());
            s.turn_completion_latched = false;
        }
    }

    /// Synchronize the Hub's tracked active turn id from an authoritative worker snapshot.
    pub fn sync_active_turn_id(&self, session_id: &str, turn_id: Option<&str>) {
        if let Some(s) = self.inner.sessions.lock().get_mut(session_id) {
            if s.active_turn_id.as_deref() != turn_id {
                s.active_echo = None;
            }
            s.active_turn_id = turn_id.map(str::to_owned);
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
        let (first_completion, cleared_handoff) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if let Some(tid) = turn_id
                && let Some(active) = s.active_turn_id.as_deref()
                && active != tid
            {
                return;
            }
            if turn_id.is_none() || s.active_turn_id.as_deref() == turn_id {
                s.active_turn_id = None;
            }
            let cleared_handoff =
                Self::clear_durable_handoff_head_if_matching(s, Some(s.in_flight_epoch));
            if s.turn_completion_latched || s.dispatch_pending.is_some() {
                (false, cleared_handoff)
            } else {
                s.in_flight = false;
                s.dispatch_pending = None;
                s.turn_completion_latched = true;
                (true, cleared_handoff)
            }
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
            if s.meta.status != Status::Running
                || !s.in_flight
                || s.in_flight_epoch != expected_epoch
                || s.dispatch_pending.is_some()
            {
                false
            } else {
                s.in_flight = false;
                s.dispatch_pending = None;
                s.active_turn_id = None;
                s.turn_completion_latched = true;
                true
            }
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
    /// not hide a restart-interruption that just recorded the lost prompt.
    pub fn project_runtime_status(&self, session_id: &str, status: Status, detail: Option<String>) {
        let revision = self.status_revision(session_id);
        if status == Status::Running
            && revision.is_some_and(|(status, _)| status == Status::Interrupted)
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
        if status == Status::Running {
            self.project_runtime_status(session_id, status, detail);
        } else {
            self.set_status(session_id, status, detail);
        }
    }

    pub(in crate::core) fn record_restart_interruption(&self, session_id: &str) {
        if let Some(revision) = self.status_revision(session_id) {
            self.record_restart_interruption_at(session_id, revision);
        }
    }

    pub(in crate::core) fn record_restart_interruption_at(
        &self,
        session_id: &str,
        revision: (Status, u64),
    ) -> bool {
        self.set_status_if_revision(
            session_id,
            Some(revision),
            Status::Interrupted,
            Some(crate::core::runtime_reconciliation::RESTART_DETAIL.to_owned()),
        )
    }

    /// Undo a restart interruption when the restored turn's own end replays.
    pub fn settle_restart_interruption(&self, session_id: &str) {
        let epoch = self.inner.restart_interrupted.lock().remove(session_id);
        if let Some(epoch) = epoch {
            self.set_status_if_revision(
                session_id,
                Some((Status::Interrupted, epoch)),
                Status::Running,
                None,
            );
        }
    }
}
