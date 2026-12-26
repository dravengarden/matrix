//! Existing worker predicates, kept separate from the Home transaction.
use super::*;
use crate::store::{
    background_commands::sanitize_store_text,
    subagents::{
        ERROR_MAX_BYTES, NOTICE_TEXT_MAX_BYTES, REPORT_MAX_BYTES, SettleSubagentTurn,
        SubagentCleanupState as Cleanup, SubagentState as State, SubagentTurnState,
        completion_id_for_subagent_turn,
    },
};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Capacity {
    pub active: usize,
    pub total: usize,
    pub progressing: bool,
}

pub(super) fn held(s: &Session) -> bool {
    !(matches!(s.state, State::Killed | State::Failed) && s.cleanup_state == Cleanup::Confirmed)
}

impl WorkersView {
    pub(super) fn checked(self) -> Result<Self> {
        for t in &self.turns {
            ensure!(self.session(&t.subagent_id).is_some(), "orphan worker turn");
        }
        for n in &self.notices {
            let s = self
                .session(&n.subagent_id)
                .context("orphan worker notice")?;
            ensure!(
                s.parent_session_id == n.parent_session_id
                    && self.turn(&n.subagent_id, n.turn_seq).is_some()
                    && n.completion_id
                        == completion_id_for_subagent_turn(&n.subagent_id, n.turn_seq),
                "worker notice identity mismatch"
            );
        }
        Ok(self)
    }

    #[must_use]
    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions
            .binary_search_by(|s| s.subagent_id.as_str().cmp(id))
            .ok()
            .map(|i| &self.sessions[i])
    }

    #[must_use]
    pub fn turn(&self, id: &str, seq: i64) -> Option<&Turn> {
        self.turns
            .binary_search_by(|t| (t.subagent_id.as_str(), t.turn_seq).cmp(&(id, seq)))
            .ok()
            .map(|i| &self.turns[i])
    }

    pub fn notices(&self, parent: &str) -> impl Iterator<Item = &Notice> {
        self.notices
            .iter()
            .filter(move |n| n.parent_session_id == parent)
    }

    /// A Swarm member with a worker is already counted here.
    #[must_use]
    pub fn capacity(&self, machine: &str) -> Capacity {
        let mut count = Capacity::default();
        for s in self
            .sessions
            .iter()
            .filter(|s| s.runtime_machine_id == machine)
        {
            count.active += usize::from(s.state.is_active());
            count.total += usize::from(held(s));
            count.progressing |= s.state.is_active()
                || (s.state == State::Stopping && s.cleanup_state != Cleanup::Confirmed);
        }
        count
    }

    #[must_use]
    pub fn for_revocation(&self, account: &str) -> Vec<&Session> {
        let mut workers: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| s.provider_account_id == account && held(s))
            .collect();
        workers.sort_by_key(|s| s.created_at_ms);
        workers
    }
}

pub enum Cancellation {
    Delivered {
        child: String,
        cmid: String,
        epoch: String,
        turn_id: String,
    },
    Request {
        target: SubagentStopTarget,
        operation: String,
        now: i64,
    },
    Outcome {
        child: String,
        command: String,
        outcome: String,
        error: Option<String>,
    },
}

impl Cancellation {
    pub(super) fn apply(self, s: &Session, t: &mut Turn) -> bool {
        if s.state != State::Running || t.state != SubagentTurnState::Running {
            return false;
        }
        match self {
            Self::Delivered {
                child,
                cmid,
                epoch,
                turn_id,
            } if child == s.child_session_id
                && t.delivery_cmid.is_none()
                && cmid == format!("subagent-turn:{}:{}", s.subagent_id, t.turn_seq) =>
            {
                t.delivery_worker_epoch = Some(epoch);
                t.delivery_turn_id = Some(turn_id);
                t.delivery_cmid = Some(cmid);
            }
            Self::Request {
                target,
                operation,
                now,
            } if t.stop_target().as_ref() == Some(&target)
                && t.cancel_operation_id
                    .as_ref()
                    .is_none_or(|id| *id == operation) =>
            {
                t.cancel_operation_id = Some(operation);
                t.cancel_requested_at_ms.get_or_insert(now);
                t.cancel_state.get_or_insert_with(|| "requested".to_owned());
            }
            Self::Outcome {
                child,
                command,
                outcome,
                error,
            } if child == s.child_session_id
                && t.cancel_operation_id.as_ref().is_some_and(|op| {
                    cancel_command_id(&s.parent_session_id, &s.subagent_id, t.turn_seq, op)
                        == command
                })
                && matches!(
                    outcome.as_str(),
                    "queued" | "accepted" | "not_delivered" | "stale" | "failed"
                )
                && (t.cancel_state.as_deref() == Some("requested")
                    || (matches!(t.cancel_state.as_deref(), Some("queued" | "not_delivered"))
                        && outcome != "queued")) =>
            {
                t.cancel_state = Some(outcome);
                t.cancel_error = error;
            }
            _ => return false,
        }
        true
    }
}

pub enum Delivery {
    Claim,
    Epoch(String),
    /// A trusted transcript echo for the parent's exact completion ID.
    Accepted(i64),
    /// The caller has a non-delivery receipt and has ruled out a transcript
    /// echo under the parent's queue lock. A timeout alone is insufficient.
    ProvenUndelivered {
        started_at_ms: i64,
        worker_epoch: Option<String>,
        receipt_key: String,
    },
    Unknown(String),
    Consumed,
}

impl Delivery {
    pub(super) fn apply(self, n: &mut Notice, command: &str, now: i64) -> bool {
        use NoticeDeliveryState::{Accepted, Consumed, Enqueued, Unknown};
        let unconfirmed = n.state == Unknown && n.reason.as_deref() == Some("dispatch_unconfirmed");
        // Main clears the command when it settles an uncertain dispatch. The
        // transcript still identifies the exact completion, even after a move.
        let by_completion = n.dispatch_command_id.is_none()
            && match self {
                Self::Accepted(_) => unconfirmed,
                Self::Consumed => n.state == Accepted && n.echo_seq.is_some(),
                _ => false,
            };
        if !by_completion
            && (command.is_empty()
                || (!matches!(self, Self::Claim)
                    && n.dispatch_command_id.as_deref() != Some(command)))
        {
            return false;
        }
        match self {
            Self::Claim
                if n.state == Enqueued
                    && n.dispatch_started_at_ms.is_none()
                    && n.dispatch_command_id.is_none()
                    && n.dispatch_worker_epoch.is_none()
                    && n.echo_seq.is_none() =>
            {
                n.dispatch_started_at_ms = Some(now);
                n.dispatch_command_id = Some(command.to_owned());
            }
            Self::Epoch(epoch) if n.state == Enqueued && n.dispatch_worker_epoch.is_none() => {
                n.dispatch_worker_epoch = Some(epoch);
            }
            Self::ProvenUndelivered {
                started_at_ms,
                worker_epoch,
                receipt_key,
            } if (n.state == Enqueued || unconfirmed)
                && n.echo_seq.is_none()
                && n.dispatch_started_at_ms == Some(started_at_ms)
                && n.dispatch_worker_epoch == worker_epoch
                && !receipt_key.is_empty()
                && n.last_undelivered_key.as_ref() != Some(&receipt_key) =>
            {
                n.state = Enqueued;
                n.reason = None;
                n.dispatch_started_at_ms = None;
                n.dispatch_command_id = None;
                n.dispatch_worker_epoch = None;
                n.last_undelivered_key = Some(receipt_key);
            }
            Self::Accepted(seq) if seq >= 0 && (n.state == Enqueued || unconfirmed) => {
                n.state = Accepted;
                n.echo_seq.get_or_insert(seq.unsigned_abs());
                n.reason = None;
            }
            Self::Unknown(reason) if matches!(n.state, Enqueued | Accepted) => {
                n.state = Unknown;
                n.reason = Some(reason);
            }
            Self::Consumed if n.state == Accepted => n.state = Consumed,
            _ => return false,
        }
        n.updated_at_ms = now.max(n.updated_at_ms.saturating_add(1));
        true
    }
}

pub(super) fn settle(req: SettleSubagentTurn, s: &mut Session, t: &mut Turn) -> Option<Notice> {
    let now = req.now_ms;
    t.report = req
        .report
        .map(|v| sanitize_store_text(&v, REPORT_MAX_BYTES));
    t.error = req.error.map(|v| sanitize_store_text(&v, ERROR_MAX_BYTES));
    t.state = req.turn_state;
    t.finished_at_ms = Some(now);
    t.cancel_state = t.cancel_operation_id.as_ref().map(|_| "settled".to_owned());
    s.state = req.next_session_state;
    if t.report.is_some() {
        s.last_report.clone_from(&t.report);
    }
    s.last_error.clone_from(&t.error);
    s.snapshot_revision += 1;
    s.updated_at_ms = now.max(s.updated_at_ms.saturating_add(1));
    if s.clear_generation != req.current_parent_clear_generation {
        return None;
    }
    Some(Notice {
        completion_id: completion_id_for_subagent_turn(&s.subagent_id, t.turn_seq),
        subagent_id: s.subagent_id.clone(),
        turn_seq: t.turn_seq,
        parent_session_id: s.parent_session_id.clone(),
        clear_generation: s.clear_generation,
        state: NoticeDeliveryState::Enqueued,
        dispatch_started_at_ms: None,
        dispatch_command_id: None,
        dispatch_worker_epoch: None,
        echo_seq: None,
        reason: None,
        last_undelivered_key: None,
        notice_text: sanitize_store_text(&req.notice_text?, NOTICE_TEXT_MAX_BYTES),
        created_at_ms: now,
        updated_at_ms: now,
    })
}

/// After a restore neither copy can prove that an unacknowledged effect never
/// ran. Keep the cleanup obligation. Never restart a turn or dispatch a notice.
pub(super) fn uncertain(mut kept: WorkersView, other: Option<&WorkersView>) -> WorkersView {
    // A reused ID with a different child or start is not proof of cleanup.
    let mut matched = std::collections::BTreeSet::new();
    let mut killed = std::collections::BTreeSet::new();
    for s in &mut kept.sessions {
        let prior = other
            .and_then(|rows| rows.session(&s.subagent_id))
            .filter(|old| {
                old.child_session_id == s.child_session_id
                    && old.parent_session_id == s.parent_session_id
                    && old.operation_id == s.operation_id
                    && old.args_hash == s.args_hash
            });
        if let Some(old) = prior {
            matched.insert(s.subagent_id.as_str());
            if old.state == State::Killed
                && (s.state != State::Killed || old.cleanup_state == Cleanup::Confirmed)
            {
                s.state = State::Killed;
                s.cleanup_state = old.cleanup_state;
                s.killed_at_ms = old.killed_at_ms.or(s.killed_at_ms);
            }
        }
        if s.state == State::Killed {
            killed.insert(s.subagent_id.as_str());
        } else if s.state.is_active()
            || (held(s)
                && prior.is_some_and(|old| old.state.is_active() || old.state == State::Stopping))
        {
            s.state = State::Stopping;
            s.cleanup_state = Cleanup::Unconfirmed;
        }
    }
    for t in &mut kept.turns {
        let prior = other
            .and_then(|rows| rows.turn(&t.subagent_id, t.turn_seq))
            .filter(|old| {
                matched.contains(t.subagent_id.as_str())
                    && old.operation_id == t.operation_id
                    && old.args_hash == t.args_hash
            });
        if let Some(old) = prior {
            if old.state == SubagentTurnState::Stopped {
                t.state = SubagentTurnState::Stopped;
                t.finished_at_ms = old.finished_at_ms.or(t.finished_at_ms);
            }
            if old.cancel_operation_id.is_some()
                && (t.cancel_operation_id.is_none()
                    || (t.cancel_operation_id == old.cancel_operation_id
                        && old.cancel_state.as_deref() == Some("settled")))
            {
                t.cancel_operation_id.clone_from(&old.cancel_operation_id);
                t.cancel_requested_at_ms = old.cancel_requested_at_ms;
                t.cancel_error.clone_from(&old.cancel_error);
            }
        }
        if matches!(
            t.state,
            SubagentTurnState::Starting | SubagentTurnState::Running
        ) {
            if killed.contains(t.subagent_id.as_str()) {
                t.state = SubagentTurnState::Stopped;
            } else {
                t.state = SubagentTurnState::Failed;
                t.error = Some("worker outcome unknown after restore".into());
            }
        }
        if t.cancel_operation_id.is_some() {
            t.cancel_state = Some("settled".into());
        }
    }
    for n in &mut kept.notices {
        if n.state == NoticeDeliveryState::Consumed {
            continue;
        }
        let prior = other.and_then(|rows| {
            rows.notices.iter().find(|old| {
                old.completion_id == n.completion_id
                    && old.parent_session_id == n.parent_session_id
                    && old.clear_generation == n.clear_generation
            })
        });
        if let Some(old) = prior.filter(|old| old.state == NoticeDeliveryState::Consumed) {
            n.state = NoticeDeliveryState::Consumed;
            n.reason.clone_from(&old.reason);
            n.echo_seq = old.echo_seq.or(n.echo_seq);
            continue;
        }
        if n.state != NoticeDeliveryState::Enqueued {
            continue;
        }
        if killed.contains(n.subagent_id.as_str()) {
            n.state = NoticeDeliveryState::Consumed;
            n.reason = Some("subagent_killed".into());
            continue;
        }
        // A later claim may exist only on the side being discarded.
        if let Some(prior) = prior
            && n.dispatch_started_at_ms.is_none()
            && n.dispatch_command_id.is_none()
            && n.dispatch_worker_epoch.is_none()
            && n.echo_seq.is_none()
        {
            n.dispatch_started_at_ms = prior.dispatch_started_at_ms;
            n.dispatch_command_id.clone_from(&prior.dispatch_command_id);
            n.dispatch_worker_epoch
                .clone_from(&prior.dispatch_worker_epoch);
            n.echo_seq = prior.echo_seq;
        }
        n.state = NoticeDeliveryState::Unknown;
        n.reason = Some("restore_unconfirmed".into());
    }
    kept
}
