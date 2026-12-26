//! Durable pre-reload rollback state, atomic commit confirmation, stop-attempt
//! phase persistence, restart recovery, and uncertain-timeout reconciliation
//! for [`Hub`] Provider reloads.

use std::{
    pin::Pin,
    task::{Context, Poll, Waker},
};

use super::*;
use crate::matrix_session_rules::reload::{Cancel, Reload, State, Uncertain, Undo};

/// The stored record; [`reload`] decides what it allows.
pub(crate) type ProviderReloadRollback =
    reload::Rollback<cowboy_provider_sdk::ProviderBehaviorContract>;

#[derive(Debug, Clone)]
pub(in crate::core) struct ProviderReloadRollbackSlot {
    pub(super) rollback: ProviderReloadRollback,
    /// `true` only when hydrated from durable settings after a Controller
    /// restart; live reloads always start with `restored: false` so restart
    /// recovery never mistakes a live reload for an interrupted one (R3-H4).
    pub(super) restored: bool,
    pub(super) state: State,
    pub(super) commit_ack: Option<StoreAckCell>,
    pub(super) commit_wake_spawned: bool,
    pub(super) stop_attempt_ack: Option<(String, StoreAckCell)>,
    pub(super) stop_attempt_confirmed: Option<String>,
    pub(super) stop_attempt_wake_spawned: bool,
}

impl ProviderReloadRollbackSlot {
    /// A live reload whose commit stands at `commit`.
    pub(super) fn new(
        rollback: ProviderReloadRollback,
        commit: Commit,
        commit_ack: Option<StoreAckCell>,
    ) -> Self {
        Self {
            rollback,
            restored: false,
            state: State {
                commit,
                undo: Undo::Idle,
            },
            commit_ack,
            commit_wake_spawned: false,
            stop_attempt_ack: None,
            stop_attempt_confirmed: None,
            stop_attempt_wake_spawned: false,
        }
    }

    fn decide(&mut self, command: reload::Command) -> Option<reload::Event> {
        let outcome = settled(Reload::decide(&self.state, command, rule_now()));
        self.state = outcome.state;
        outcome.events.into_iter().next()
    }

    /// Whether storage has confirmed this reload, without waiting for it.
    fn commit_answered(&mut self) -> bool {
        if self.state.commit == Commit::Waiting {
            let Some(cell) = self.commit_ack.clone() else {
                return true;
            };
            // Whoever else holds or took the answer records it.
            let Ok(mut answer) = cell.try_lock() else {
                return false;
            };
            let Some(receiver) = answer.as_mut() else {
                return false;
            };
            let mut context = Context::from_waker(Waker::noop());
            let Poll::Ready(outcome) = Pin::new(receiver).poll(&mut context) else {
                return false;
            };
            *answer = None;
            self.decide(commit_answer(outcome));
        }
        self.state.commit == Commit::Confirmed
    }
}

/// What the answer to a reload's write says.
fn commit_answer(
    outcome: Result<Result<bool, String>, tokio::sync::oneshot::error::RecvError>,
) -> reload::Command {
    match outcome {
        Ok(Ok(applied)) => reload::Command::Answered { applied },
        Ok(Err(reason)) => reload::Command::AnswerLost { reason },
        Err(_) => reload::Command::AnswerLost {
            reason: "store writer dropped Provider reload acknowledgment".to_owned(),
        },
    }
}

/// What a caller does about a commit in this state, once it has settled.
fn commit_outcome(
    session_id: &str,
    operation: &str,
    commit: &Commit,
) -> Option<ReloadCommitOutcome> {
    Some(match commit {
        Commit::Waiting => return None,
        Commit::Confirmed => ReloadCommitOutcome::Confirmed,
        Commit::Rejected { reason } => ReloadCommitOutcome::DefinitivelyRejected {
            operation: operation.to_owned(),
            reason: reason.clone(),
        },
        Commit::Unknown { reason } => ReloadCommitOutcome::Unknown {
            operation: operation.to_owned(),
            rollback_key: rollback_setting_key(session_id),
            reason: reason.clone(),
        },
    })
}

/// Outcome of waiting for the atomic `ReloadProviderWithRollback` store
/// transaction before dispatching reset frames to Machine (R2-H7, R3-H8).
type StoreAckCell =
    Arc<tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<Result<bool, String>>>>>;

#[derive(Debug)]
pub(crate) enum ReloadCommitOutcome {
    Confirmed,
    PendingRetry,
    /// SQL definitively refused the CAS write (nothing committed); safe to
    /// revert Hub in-memory, for exactly this reload.
    DefinitivelyRejected {
        operation: String,
        reason: String,
    },
    /// Ambiguous store/transport error or dropped ack where SQL may have
    /// committed and lost the reply; caller MUST reconcile by durable
    /// `operation_id` before reverting Hub (R3-H8).
    Unknown {
        operation: String,
        rollback_key: String,
        reason: String,
    },
}

/// A session that still starts because of a Provider reload.
#[derive(Debug)]
pub(crate) struct StartingReload {
    pub(crate) session_id: String,
    /// The way back has begun, and storage has not said how it ended.
    pub(crate) undoing: bool,
}

/// Outcome of reconciling an ambiguous reload commit write against live SQL
/// by durable `operation_id` (R3-H8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitReconcile {
    Confirmed,
    NotCommitted,
    Superseded,
}

/// Outcome of durably marking `reload::Phase::StopAttempted` via a single
/// acknowledged compare-and-set store write before writing
/// `StopSession("reset-...")` to Machine (R2-H1, R3-H10, R3-M14).
pub(crate) enum StopAttemptOutcome {
    Confirmed,
    PendingRetry { queue_full: bool, reason: String },
    DefinitivelyRejected(String),
}

/// Result of reconciling an uncertain timed-out rollback against the
/// authoritative durable SQL row (R2-H2).
pub(crate) enum UncertainRollbackReconcile {
    RestoredHub,
    StillPendingInStore,
    Superseded,
}

/// Prepared two-phase rollback awaiting FIFO store confirmation before Hub
/// restores the pre-reload release pin.
#[derive(Debug, Clone)]
pub(crate) struct PreparedProviderReloadRollback {
    session_id: String,
    rollback: ProviderReloadRollback,
}

impl PreparedProviderReloadRollback {
    pub(crate) fn rollback_key(&self) -> String {
        rollback_setting_key(&self.session_id)
    }
}

/// Result of preparing a Provider reload rollback through the FIFO store writer.
pub(crate) enum PrepareProviderReloadRollback {
    /// No rollback applies (cleared, no matching rollback, or kept worker does
    /// not match the exact pre-reload identity).
    NotApplicable,
    /// No store writer attached (in-memory test mode); Hub already restored.
    AppliedWithoutStore,
    /// Acknowledged `StoreWrite::RollbackProvider` was enqueued in FIFO order.
    /// Await `StoreAckRx`; call [`Hub::commit_provider_reload_rollback`] only
    /// when `Ok(Ok(true))` confirms the DB binding.
    Pending(
        Box<PreparedProviderReloadRollback>,
        hub_managed_calls::StoreAckRx,
    ),
    /// Store queue was full or closed; Hub memory was not mutated.
    StoreRejected(&'static str),
    /// The session has the record of another reload by now, which goes on.
    Superseded,
}

/// As when the store finds the record of another reload.
fn stop_of_an_earlier_reload() -> StopAttemptOutcome {
    let reason = "the stop belongs to a reload that is over";
    StopAttemptOutcome::DefinitivelyRejected(reason.to_owned())
}

type CancelledUpdateRecord = (ProviderUpdate, String, String, String);

pub(super) fn rollback_setting_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX
    )
}

fn worker_matches_rollback(
    session: &Session,
    rollback: &ProviderReloadRollback,
    worker: &WorkerSnapshot,
) -> bool {
    if !worker.has_connected_owner()
        || matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
        || worker.agent_session_id != session.meta.agent_session_id
    {
        return false;
    }
    let Some(launch) = worker.launch.as_ref() else {
        return false;
    };
    launch.session_id == session.meta.id
        && launch.provider == session.meta.provider
        && launch.provider_account_id == session.meta.provider_account_id
        && launch.provider_auth_generation == session.meta.provider_auth_generation
        && launch.cwd == session.meta.cwd
        && launch.execution_binding == session.meta.execution_binding
        && launch.system == session.meta.system
        && launch.provider_behavior == rollback.behavior
        && launch.provider_version == rollback.version
        && launch.provider_generation_digest == rollback.digest
        && session.meta.provider_version == rollback.target_version
        && session.meta.provider_generation_digest == rollback.target_digest
}

fn restore_session_meta_from_rollback(
    session: &mut Session,
    rollback: &ProviderReloadRollback,
) -> Option<CancelledUpdateRecord> {
    session.meta.provider_version.clone_from(&rollback.version);
    session
        .meta
        .provider_generation_digest
        .clone_from(&rollback.digest);
    session
        .meta
        .provider_behavior
        .clone_from(&rollback.behavior);
    session.config_previews.initial = None;
    session.lifecycle_epoch = session.lifecycle_epoch.wrapping_add(1);
    take_cancelled_update_record(session, &rollback.target_version, &rollback.target_digest)
}

fn take_cancelled_update_record(
    session: &mut Session,
    target_version: &str,
    target_digest: &str,
) -> Option<CancelledUpdateRecord> {
    session
        .meta
        .provider_update
        .take_if(|update| update.to == target_version)
        .map(|update| {
            (
                update,
                session.meta.machine_id.clone(),
                session.meta.provider.clone(),
                target_digest.to_owned(),
            )
        })
}

enum RollbackPreparePlan {
    NotApplicable {
        cancelled_update: Option<CancelledUpdateRecord>,
        /// The reload whose record goes.
        ended: Option<String>,
    },
    AppliedWithoutStore {
        cancelled_update: Option<CancelledUpdateRecord>,
        ended: String,
    },
    Enqueued(
        Box<PreparedProviderReloadRollback>,
        hub_managed_calls::StoreAckRx,
    ),
    StoreRejected(&'static str),
    Superseded,
}

impl Hub {
    /// Which reload the session has a record of. Whoever ends that one asks while it
    /// still holds the session: another reload can begin as soon as it lets go.
    pub(crate) fn provider_reload_operation(&self, session_id: &str) -> Option<String> {
        let (rollback, ..) = self.load_provider_reload_rollback(session_id)?;
        Some(rollback.operation_id)
    }

    /// The reload that ends when the session, which the caller holds, gets `status`.
    pub(in crate::core) fn reload_ended_by(&self, id: &str, status: Status) -> Option<String> {
        (status != Status::Starting)
            .then(|| self.provider_reload_operation(id))
            .flatten()
    }

    /// That status is there. A crash alone does not end one that is being undone.
    pub(in crate::core) fn end_reload(&self, id: &str, status: Status, ended: Option<String>) {
        if let Some(ended) = ended
            && !(status == Status::Crashed
                && self.has_active_or_uncertain_provider_reload_rollback(id))
        {
            self.clear_provider_reload_rollback(id, &ended);
        }
    }

    /// The reload `operation` is over. Leaves the record of any other alone.
    pub(crate) fn clear_provider_reload_rollback(&self, session_id: &str, operation: &str) {
        self.forget_provider_reload(session_id, operation, true);
    }

    /// Slot, setting and its write change under one lock, as when a reload begins.
    /// So the store gets the two in the order in which they happened.
    fn forget_provider_reload(&self, session_id: &str, operation: &str, stored: bool) {
        let key = rollback_setting_key(session_id);
        let mut slots = self.inner.provider_reload_rollbacks.lock();
        let ended = match slots.get(session_id) {
            Some(slot) => slot.rollback.operation_id == operation,
            None => (self.stored_provider_reload_rollback(session_id))
                .is_some_and(|rollback| rollback.operation_id == operation),
        };
        if !ended {
            return;
        }
        slots.remove(session_id);
        if self.setting(&key).is_some() {
            if stored {
                self.set_setting(key, serde_json::Value::Null);
            } else {
                self.inner.settings.lock().remove(&key);
            }
        }
    }

    pub(crate) fn has_active_or_uncertain_provider_reload_rollback(
        &self,
        session_id: &str,
    ) -> bool {
        self.inner
            .provider_reload_rollbacks
            .lock()
            .get(session_id)
            .is_some_and(|slot| slot.state.undo != Undo::Idle)
    }

    pub(crate) fn rollback_setting_key(session_id: &str) -> String {
        rollback_setting_key(session_id)
    }

    pub(super) fn is_provider_reload_pin_fenced_for_reconcile(
        &self,
        session_id: &str,
        meta: &SessionMeta,
    ) -> bool {
        let Some((rollback, undo, _restored)) = self.load_provider_reload_rollback(session_id)
        else {
            return false;
        };
        rollback.targets(&meta.provider_version, &meta.provider_generation_digest)
            && reload::fences_pin(rollback.phase, undo)
    }

    /// Wait until the atomic `ReloadProviderWithRollback` transaction for
    /// `expected_target` has durably committed before dispatching reset frames
    /// to Machine (R2-H7, R3-H8, R3-M14). On timeout the ack receiver is
    /// retained and, when `wake` is provided, a single background waiter wakes
    /// the command pump as soon as the ack settles.
    pub(crate) async fn confirm_provider_reload_committed_with_wake(
        &self,
        session_id: &str,
        expected_target: (&str, &str),
        timeout: std::time::Duration,
        wake: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    ) -> ReloadCommitOutcome {
        let (target_version, target_digest) = expected_target;
        // The answer to come is that of this reload, not of another to the same
        // release that begins meanwhile.
        let (operation, commit_ack) = {
            let rollbacks = self.inner.provider_reload_rollbacks.lock();
            let Some(slot) = rollbacks
                .get(session_id)
                .filter(|slot| slot.rollback.targets(target_version, target_digest))
            else {
                return ReloadCommitOutcome::Confirmed;
            };
            let operation = &slot.rollback.operation_id;
            if let Some(outcome) = commit_outcome(session_id, operation, &slot.state.commit) {
                return outcome;
            }
            (slot.rollback.operation_id.clone(), slot.commit_ack.clone())
        };
        let Some(commit_ack) = commit_ack else {
            return ReloadCommitOutcome::Confirmed;
        };
        let Ok(mut rx_guard) = commit_ack.try_lock() else {
            // A background settlement waiter is already awaiting this receiver
            // and will wake the command pump as soon as it resolves (R3-M14).
            return ReloadCommitOutcome::PendingRetry;
        };
        {
            let rollbacks = self.inner.provider_reload_rollbacks.lock();
            let Some(slot) = rollbacks
                .get(session_id)
                .filter(|slot| slot.rollback.operation_id == operation)
            else {
                return ReloadCommitOutcome::Confirmed;
            };
            let operation = &slot.rollback.operation_id;
            if let Some(outcome) = commit_outcome(session_id, operation, &slot.state.commit) {
                return outcome;
            }
        }
        let Some(mut rx) = rx_guard.take() else {
            return ReloadCommitOutcome::Confirmed;
        };
        match tokio::time::timeout(timeout, &mut rx).await {
            Ok(outcome) => {
                drop(rx_guard);
                self.record_commit_ack_outcome(session_id, &operation, outcome)
            }
            Err(_) => {
                *rx_guard = Some(rx);
                drop(rx_guard);
                if let Some(wake) = wake {
                    let should_spawn = {
                        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
                        if let Some(slot) = rollbacks.get_mut(session_id).filter(|slot| {
                            slot.rollback.operation_id == operation && !slot.commit_wake_spawned
                        }) {
                            slot.commit_wake_spawned = true;
                            true
                        } else {
                            false
                        }
                    };
                    if should_spawn {
                        let hub = self.clone();
                        let session_id = session_id.to_owned();
                        tokio::spawn(async move {
                            let mut guard = commit_ack.lock().await;
                            if let Some(rx) = guard.take() {
                                let outcome = rx.await;
                                drop(guard);
                                let _ =
                                    hub.record_commit_ack_outcome(&session_id, &operation, outcome);
                                let _ = wake.send(());
                            }
                        });
                    }
                }
                ReloadCommitOutcome::PendingRetry
            }
        }
    }

    fn record_commit_ack_outcome(
        &self,
        session_id: &str,
        operation: &str,
        outcome: Result<Result<bool, String>, tokio::sync::oneshot::error::RecvError>,
    ) -> ReloadCommitOutcome {
        let command = commit_answer(outcome);
        // The answer is reported even when its reload was superseded meanwhile.
        let answer = settled(Reload::decide(
            &State::default(),
            command.clone(),
            rule_now(),
        ));
        if let Some(slot) = self
            .inner
            .provider_reload_rollbacks
            .lock()
            .get_mut(session_id)
            && slot.rollback.operation_id == operation
        {
            slot.decide(command);
        }
        commit_outcome(session_id, operation, &answer.state.commit)
            .expect("an answer settles the commit")
    }

    /// Reconcile an ambiguous `ReloadProviderWithRollback` store error against
    /// the authoritative SQL `(sessions, settings)` state by durable
    /// `operation_id` before deciding whether to proceed or revert Hub (R3-H8).
    pub(crate) fn reconcile_provider_reload_commit_from_store(
        &self,
        session_id: &str,
        operation: &str,
        durable_version: &str,
        durable_digest: &str,
        durable_setting: Option<&serde_json::Value>,
    ) -> CommitReconcile {
        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
        let Some(slot) = rollbacks
            .get_mut(session_id)
            .filter(|slot| slot.rollback.operation_id == operation)
        else {
            return CommitReconcile::Superseded;
        };
        let stored = slot
            .rollback
            .stored(durable_version, durable_digest, durable_setting);
        match slot.decide(reload::Command::ReadBack { stored }) {
            Some(reload::Event::Settled {
                commit: Commit::Confirmed,
            }) => CommitReconcile::Confirmed,
            Some(reload::Event::Settled { .. }) => CommitReconcile::NotCommitted,
            _ => CommitReconcile::Superseded,
        }
    }

    /// Durably persist `reload::Phase::StopAttempted` together with
    /// `stop_command_id` via ONE acknowledged compare-and-set store write
    /// BEFORE writing `StopSession("reset-...")` to Machine so a Controller
    /// restart after the stop leaves can never roll back a reset already
    /// underway and a discarded/quarantined write can never be falsely
    /// confirmed by a FIFO barrier (R2-H1, R3-H10, R3-M14).
    ///
    /// The phase is durable once per reload, not once per stop. A Clear (or any
    /// other reset) that supersedes the reload after its first stop left stages
    /// a second stop under a new ID; the recorded phase already fences it, so it
    /// is confirmed without another write. The record keeps the first stop's
    /// ID, so a refusal of the second stop can never roll the reload back.
    #[cfg(test)]
    pub(crate) async fn persist_reload_stop_attempted(
        &self,
        session_id: &str,
        stop_command_id: &str,
        timeout: std::time::Duration,
    ) -> StopAttemptOutcome {
        self.persist_reload_stop_attempted_with_wake(session_id, stop_command_id, timeout, None)
            .await
    }

    pub(crate) async fn persist_reload_stop_attempted_with_wake(
        &self,
        session_id: &str,
        stop_command_id: &str,
        timeout: std::time::Duration,
        wake: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    ) -> StopAttemptOutcome {
        let Some((rollback, undo, _restored)) = self.load_provider_reload_rollback(session_id)
        else {
            return StopAttemptOutcome::Confirmed;
        };
        if undo != Undo::Idle {
            return StopAttemptOutcome::DefinitivelyRejected(
                "Provider reload rollback is already in flight".to_owned(),
            );
        }
        let Some(updated) = rollback.with_stop(stop_command_id) else {
            return StopAttemptOutcome::Confirmed;
        };
        let existing_ack = {
            let rollbacks = self.inner.provider_reload_rollbacks.lock();
            if let Some(slot) = rollbacks.get(session_id)
                && slot.rollback.operation_id == rollback.operation_id
            {
                slot.stop_attempt_ack
                    .as_ref()
                    .filter(|(cmd, _)| cmd == stop_command_id)
                    .map(|(_, ack)| Arc::clone(ack))
            } else {
                None
            }
        };
        match self
            .confirm_provider_reload_committed_with_wake(
                session_id,
                (&rollback.target_version, &rollback.target_digest),
                timeout,
                wake.clone(),
            )
            .await
        {
            ReloadCommitOutcome::Confirmed => {}
            ReloadCommitOutcome::PendingRetry => {
                return StopAttemptOutcome::PendingRetry {
                    queue_full: false,
                    reason: "Provider reload persistence commit still pending".to_owned(),
                };
            }
            ReloadCommitOutcome::DefinitivelyRejected { reason, .. } => {
                return StopAttemptOutcome::DefinitivelyRejected(reason);
            }
            ReloadCommitOutcome::Unknown { reason, .. } => {
                return StopAttemptOutcome::PendingRetry {
                    queue_full: false,
                    reason,
                };
            }
        }
        let key = rollback_setting_key(session_id);
        let value = match serde_json::to_value(&updated) {
            Ok(value) => value,
            Err(error) => {
                return StopAttemptOutcome::DefinitivelyRejected(format!(
                    "serializing reload stop phase: {error}"
                ));
            }
        };
        let Some(tx) = self.inner.store_tx.as_ref() else {
            return self.record_local_stop_attempt_without_store(
                session_id,
                stop_command_id,
                key,
                value,
                updated,
            );
        };
        let stop_ack = match existing_ack {
            Some(ack) => ack,
            None => match self.enqueue_stop_attempt_cas(
                tx,
                session_id,
                stop_command_id,
                &rollback,
                &updated,
                &key,
                &value,
            ) {
                Ok(ack) => ack,
                Err(outcome) => return outcome,
            },
        };
        let Ok(mut rx_guard) = stop_ack.try_lock() else {
            return StopAttemptOutcome::PendingRetry {
                queue_full: false,
                reason: "waiting for in-flight reload stop phase CAS confirmation".to_owned(),
            };
        };
        if let Some(slot) = self.inner.provider_reload_rollbacks.lock().get(session_id)
            && slot.rollback.operation_id == updated.operation_id
            && slot.stop_attempt_confirmed.as_deref() == Some(stop_command_id)
        {
            return StopAttemptOutcome::Confirmed;
        }
        let Some(mut rx) = rx_guard.take() else {
            return StopAttemptOutcome::PendingRetry {
                queue_full: false,
                reason: "reload stop phase CAS receiver already settled".to_owned(),
            };
        };
        match tokio::time::timeout(timeout, &mut rx).await {
            Ok(outcome) => {
                drop(rx_guard);
                self.record_stop_attempt_ack_outcome(
                    session_id,
                    stop_command_id,
                    &updated,
                    &key,
                    &value,
                    outcome,
                )
            }
            Err(_) => {
                *rx_guard = Some(rx);
                drop(rx_guard);
                if let Some(wake) = wake {
                    self.spawn_stop_attempt_wake_waiter(
                        session_id,
                        stop_command_id,
                        stop_ack,
                        updated,
                        key,
                        value,
                        wake,
                    );
                }
                StopAttemptOutcome::PendingRetry {
                    queue_full: false,
                    reason: "timed out waiting for durable reload stop phase CAS".to_owned(),
                }
            }
        }
    }

    fn record_local_stop_attempt_without_store(
        &self,
        session_id: &str,
        stop_command_id: &str,
        key: String,
        value: serde_json::Value,
        updated: ProviderReloadRollback,
    ) -> StopAttemptOutcome {
        let mut slots = self.inner.provider_reload_rollbacks.lock();
        if !self.reload_stands(&slots, session_id, &updated) {
            return stop_of_an_earlier_reload();
        }
        self.inner.settings.lock().insert(key, value);
        slots.insert(
            session_id.to_owned(),
            ProviderReloadRollbackSlot {
                stop_attempt_confirmed: Some(stop_command_id.to_owned()),
                ..ProviderReloadRollbackSlot::new(updated, Commit::Confirmed, None)
            },
        );
        StopAttemptOutcome::Confirmed
    }

    /// Whether the session still has the record of this very reload. Another may
    /// have begun while somebody waited, also one to the same release.
    fn reload_stands(
        &self,
        slots: &HashMap<String, ProviderReloadRollbackSlot>,
        session_id: &str,
        record: &ProviderReloadRollback,
    ) -> bool {
        match slots.get(session_id) {
            Some(slot) => slot.rollback.operation_id == record.operation_id,
            None => (self.stored_provider_reload_rollback(session_id))
                .is_some_and(|stored| stored.operation_id == record.operation_id),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_stop_attempt_cas(
        &self,
        tx: &StoreSink,
        session_id: &str,
        stop_command_id: &str,
        rollback: &ProviderReloadRollback,
        updated: &ProviderReloadRollback,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<StoreAckCell, StopAttemptOutcome> {
        // Held over the write, so no other reload begins between the two.
        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
        if !self.reload_stands(&rollbacks, session_id, rollback) {
            return Err(stop_of_an_earlier_reload());
        }
        let (ack_id, rx) = self.inner.store_acks.allocate();
        if !tx.send(StoreWrite::MarkReloadStopAttempted {
            session_id: session_id.to_owned(),
            rollback_key: key.to_owned(),
            expected_operation_id: updated.operation_id.clone(),
            expected_target_version: updated.target_version.clone(),
            expected_target_digest: updated.target_digest.clone(),
            rollback_value: value.clone(),
            ack_id: Some(ack_id),
        }) {
            self.inner.store_acks.cancel(ack_id);
            return Err(StopAttemptOutcome::PendingRetry {
                queue_full: true,
                reason: "store queue full before persisting reload stop phase".to_owned(),
            });
        }
        let ack = Arc::new(tokio::sync::Mutex::new(Some(rx)));
        if let Some(slot) = rollbacks.get_mut(session_id) {
            slot.stop_attempt_ack = Some((stop_command_id.to_owned(), Arc::clone(&ack)));
            slot.stop_attempt_wake_spawned = false;
        } else {
            rollbacks.insert(
                session_id.to_owned(),
                ProviderReloadRollbackSlot {
                    stop_attempt_ack: Some((stop_command_id.to_owned(), Arc::clone(&ack))),
                    ..ProviderReloadRollbackSlot::new(rollback.clone(), Commit::Confirmed, None)
                },
            );
        }
        Ok(ack)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_stop_attempt_wake_waiter(
        &self,
        session_id: &str,
        stop_command_id: &str,
        stop_ack: StoreAckCell,
        updated: ProviderReloadRollback,
        key: String,
        value: serde_json::Value,
        wake: tokio::sync::mpsc::UnboundedSender<()>,
    ) {
        let should_spawn = {
            let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
            if let Some(slot) = rollbacks.get_mut(session_id).filter(|slot| {
                slot.rollback.operation_id == updated.operation_id
                    && !slot.stop_attempt_wake_spawned
            }) {
                slot.stop_attempt_wake_spawned = true;
                true
            } else {
                false
            }
        };
        if !should_spawn {
            return;
        }
        let hub = self.clone();
        let session_id = session_id.to_owned();
        let stop_command_id = stop_command_id.to_owned();
        tokio::spawn(async move {
            let mut guard = stop_ack.lock().await;
            if let Some(rx) = guard.take() {
                let outcome = rx.await;
                drop(guard);
                let _ = hub.record_stop_attempt_ack_outcome(
                    &session_id,
                    &stop_command_id,
                    &updated,
                    &key,
                    &value,
                    outcome,
                );
                let _ = wake.send(());
            }
        });
    }

    fn record_stop_attempt_ack_outcome(
        &self,
        session_id: &str,
        stop_command_id: &str,
        updated: &ProviderReloadRollback,
        key: &str,
        value: &serde_json::Value,
        outcome: Result<Result<bool, String>, tokio::sync::oneshot::error::RecvError>,
    ) -> StopAttemptOutcome {
        let clear_ack = |rollbacks: &mut HashMap<String, ProviderReloadRollbackSlot>| {
            if let Some(slot) = rollbacks.get_mut(session_id)
                && slot.rollback.operation_id == updated.operation_id
            {
                slot.stop_attempt_ack = None;
                slot.stop_attempt_wake_spawned = false;
            }
        };
        match outcome {
            Ok(Ok(true)) => {
                let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
                let Some(slot) = (rollbacks.get_mut(session_id))
                    .filter(|slot| slot.rollback.operation_id == updated.operation_id)
                else {
                    return stop_of_an_earlier_reload();
                };
                let mut settings = self.inner.settings.lock();
                settings.insert(key.to_owned(), value.clone());
                slot.rollback = updated.clone();
                slot.stop_attempt_confirmed = Some(stop_command_id.to_owned());
                slot.stop_attempt_ack = None;
                slot.stop_attempt_wake_spawned = false;
                StopAttemptOutcome::Confirmed
            }
            Ok(Ok(false)) => {
                clear_ack(&mut self.inner.provider_reload_rollbacks.lock());
                StopAttemptOutcome::DefinitivelyRejected(
                    "reload stop phase CAS did not match active durable reload".to_owned(),
                )
            }
            Ok(Err(error)) => {
                clear_ack(&mut self.inner.provider_reload_rollbacks.lock());
                StopAttemptOutcome::PendingRetry {
                    queue_full: true,
                    reason: error,
                }
            }
            Err(_) => {
                clear_ack(&mut self.inner.provider_reload_rollbacks.lock());
                StopAttemptOutcome::PendingRetry {
                    queue_full: true,
                    reason: "store writer dropped reload stop phase CAS ack".to_owned(),
                }
            }
        }
    }

    pub(crate) fn has_provider_reload_rollback(&self, session_id: &str) -> bool {
        self.load_provider_reload_rollback(session_id).is_some()
    }

    fn load_provider_reload_rollback(
        &self,
        session_id: &str,
    ) -> Option<(ProviderReloadRollback, Undo, bool)> {
        if let Some(slot) = self
            .inner
            .provider_reload_rollbacks
            .lock()
            .get(session_id)
            .cloned()
        {
            return Some((slot.rollback, slot.state.undo, slot.restored));
        }
        let rollback = self.stored_provider_reload_rollback(session_id)?;
        Some((rollback, Undo::Idle, true))
    }

    fn stored_provider_reload_rollback(&self, session_id: &str) -> Option<ProviderReloadRollback> {
        let value = self.setting(&rollback_setting_key(session_id))?;
        serde_json::from_value(value).ok()
    }

    /// True while a cancelled Provider reload is actively awaiting FIFO store
    /// confirmation (or reconciling an uncertain timeout) for `worker`'s exact
    /// pre-reload binding.
    pub(crate) fn is_provider_reload_rollback_in_flight_for_worker(
        &self,
        worker: &WorkerSnapshot,
    ) -> bool {
        let Some(slot) = self
            .inner
            .provider_reload_rollbacks
            .lock()
            .get(&worker.session_id)
            .filter(|slot| slot.state.undo != Undo::Idle)
            .cloned()
        else {
            return false;
        };
        self.inner
            .sessions
            .lock()
            .get(&worker.session_id)
            .is_some_and(|session| worker_matches_rollback(session, &slot.rollback, worker))
    }

    pub(crate) fn has_uncertain_provider_reload_rollback_for_worker(
        &self,
        worker: &WorkerSnapshot,
    ) -> Option<ProviderReloadRollback> {
        let slot = self
            .inner
            .provider_reload_rollbacks
            .lock()
            .get(&worker.session_id)
            .filter(|slot| slot.state.undo == Undo::Uncertain)
            .cloned()?;
        self.inner
            .sessions
            .lock()
            .get(&worker.session_id)
            .filter(|session| worker_matches_rollback(session, &slot.rollback, worker))
            .map(|_| slot.rollback)
    }

    pub(crate) fn mark_provider_reload_rollback_uncertain(
        &self,
        prepared: &PreparedProviderReloadRollback,
    ) {
        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
        if let Some(slot) = rollbacks.get_mut(&prepared.session_id)
            && slot.rollback.operation_id == prepared.rollback.operation_id
        {
            slot.decide(reload::Command::UndoUncertain);
        }
    }

    /// Reconcile a timed-out or ambiguously failed uncertain rollback against
    /// the authoritative SQL `(sessions, settings)` state read directly from
    /// `Store::session_provider_reload_state` (R2-H2, R3-H8).
    pub(crate) fn reconcile_uncertain_provider_reload_rollback_from_store(
        &self,
        worker: &WorkerSnapshot,
        durable_version: &str,
        durable_digest: &str,
        durable_auth_generation: Option<u64>,
        durable_setting: Option<&serde_json::Value>,
    ) -> UncertainRollbackReconcile {
        let Some(rollback) = self.has_uncertain_provider_reload_rollback_for_worker(worker) else {
            return UncertainRollbackReconcile::Superseded;
        };
        let stored = rollback.stored(durable_version, durable_digest, durable_setting);
        // The first check needs no session; the binding is compared below.
        if reload::settle_uncertain(stored, false) == Uncertain::StillPending {
            return UncertainRollbackReconcile::StillPendingInStore;
        }
        let outcome = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(&worker.session_id) else {
                return UncertainRollbackReconcile::Superseded;
            };
            let auth_matches = session.meta.provider_account_id.is_default()
                || session.meta.provider_auth_generation == durable_auth_generation;
            let same_binding = auth_matches
                && !self.is_followed(&worker.session_id, &rollback)
                && worker_matches_rollback(session, &rollback, worker);
            if reload::settle_uncertain(stored, same_binding) == Uncertain::Restore {
                Some(restore_session_meta_from_rollback(session, &rollback))
            } else {
                None
            }
        };
        if let Some(cancelled_update) = outcome {
            self.clear_provider_reload_rollback(&worker.session_id, &rollback.operation_id);
            self.finish_cancelled_provider_update(&worker.session_id, cancelled_update, true);
            UncertainRollbackReconcile::RestoredHub
        } else {
            self.clear_slot_in_flight_flags(&worker.session_id, &rollback);
            UncertainRollbackReconcile::Superseded
        }
    }

    /// Restore Hub in-memory to the pre-reload binding ONLY when the atomic
    /// `ReloadProviderWithRollback` transaction definitively failed before
    /// committing to SQL (so SQL still holds the pre-reload binding and no
    /// reset frame ever reached Machine; R2-H7). The refusal of the reload
    /// `operation` says nothing about one that began after it, also to the
    /// same release.
    pub(crate) fn rollback_uncommitted_provider_reload(
        &self,
        session_id: &str,
        operation: &str,
    ) -> bool {
        let cancelled_update = {
            // No other reload begins while the session is held.
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return false;
            };
            let Some(rollback) = (self.load_provider_reload_rollback(session_id))
                .map(|(rollback, ..)| rollback)
                .filter(|rollback| rollback.operation_id == operation)
            else {
                return false;
            };
            let meta = &session.meta;
            if !rollback.targets(&meta.provider_version, &meta.provider_generation_digest) {
                return false;
            }
            restore_session_meta_from_rollback(session, &rollback)
        };
        self.forget_provider_reload(session_id, operation, false);
        self.finish_cancelled_provider_update(session_id, cancelled_update, true);
        true
    }

    /// Whether the session has the record of another reload than `rollback`. The
    /// store got that one after everything about `rollback`, so its release
    /// stands there, and no late answer about `rollback` may change the Hub. The
    /// caller holds the session, so that none begins meanwhile.
    fn is_followed(&self, session_id: &str, rollback: &ProviderReloadRollback) -> bool {
        self.provider_reload_operation(session_id)
            .is_some_and(|standing| standing != rollback.operation_id)
    }

    /// Whether the session has a record of a reload to `target` that is not
    /// `operation`.
    pub(crate) fn has_another_reload_to(
        &self,
        session_id: &str,
        operation: &str,
        target: (&str, &str),
    ) -> bool {
        self.load_provider_reload_rollback(session_id)
            .is_some_and(|(standing, ..)| {
                standing.operation_id != operation && standing.targets(target.0, target.1)
            })
    }

    /// Look up a durable pre-reload rollback that matches a live connected
    /// worker after a Controller restart, returning the rollback record and the
    /// candidate restored `SessionMeta` to confirm against SQL before mutating
    /// Hub. Restricted strictly to records hydrated from durable storage
    /// (`restored == true`) while `phase == BeforeStopAttempt` so a live reload
    /// in progress is never mistaken for interrupted restart recovery (R2-H1,
    /// R3-H4).
    pub(crate) fn restarted_provider_reload_rollback(
        &self,
        worker: &WorkerSnapshot,
    ) -> Option<(ProviderReloadRollback, SessionMeta)> {
        let (rollback, undo, restored) = self.load_provider_reload_rollback(&worker.session_id)?;
        if !reload::recovers_after_restart(rollback.phase, undo, restored) {
            return None;
        }
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(&worker.session_id)?;
        if !worker_matches_rollback(session, &rollback, worker) {
            return None;
        }
        let mut restored = session.meta.clone();
        restored.provider_version.clone_from(&rollback.version);
        restored
            .provider_generation_digest
            .clone_from(&rollback.digest);
        restored.provider_behavior.clone_from(&rollback.behavior);
        Some((rollback, restored))
    }

    /// Sessions of `machine` that still start because of a reload.
    pub(crate) fn starting_provider_reloads(&self, machine: Option<&str>) -> Vec<StartingReload> {
        let starting: Vec<String> = {
            let sessions = self.inner.sessions.lock();
            let here = |s: &&Session| {
                s.meta.status == Status::Starting
                    && s.cold_tail.is_none()
                    && machine.is_none_or(|machine| s.meta.machine_id == machine)
            };
            let sessions = sessions.values().filter(here);
            sessions.map(|s| s.meta.id.clone()).collect()
        };
        let reloads = starting.into_iter().filter_map(|session_id| {
            let (_, undo, _) = self.load_provider_reload_rollback(&session_id)?;
            Some(StartingReload {
                session_id,
                undoing: undo != Undo::Idle,
            })
        });
        reloads.collect()
    }

    /// The connection that would bring the stop is gone. From now on the record
    /// is that of an interrupted reload, as after a Controller restart: it gives
    /// `worker` its release back. False unless `worker` is exactly the one that
    /// the reload left, and while the stop, or the reload's own write, may still
    /// arrive. Changes this record where it is, never one that came after it.
    pub(crate) fn give_up_reload_stop(&self, worker: &WorkerSnapshot, waited: bool) -> bool {
        let id = &worker.session_id;
        let Some((record, ..)) = self.load_provider_reload_rollback(id) else {
            return false;
        };
        let matches = (self.inner.sessions.lock().get(id))
            .is_some_and(|session| worker_matches_rollback(session, &record, worker));
        if !matches {
            return false;
        }
        // From here on under one lock: another reload may have begun by now.
        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
        if !rollbacks.contains_key(id) {
            // Only stored.
            if self.stored_provider_reload_rollback(id).as_ref() != Some(&record) {
                return false;
            }
            let slot = ProviderReloadRollbackSlot {
                restored: true,
                ..ProviderReloadRollbackSlot::new(record.clone(), Commit::Confirmed, None)
            };
            rollbacks.insert(id.clone(), slot);
        }
        let slot = rollbacks.get_mut(id).expect("just looked at");
        if slot.rollback != record
            || !slot.commit_answered()
            || !reload::stop_is_lost(record.phase, slot.state.undo, waited)
        {
            return false;
        }
        slot.rollback.phase = reload::Phase::BeforeStopAttempt;
        slot.rollback.stop_command_id = None;
        slot.restored = true;
        true
    }

    /// Whether `worker` is of another release than its session.
    pub(crate) fn runs_other_release(&self, worker: &WorkerSnapshot) -> bool {
        let session = self.session_info(&worker.session_id);
        (worker.launch.as_ref().zip(session)).is_some_and(|(launch, session)| {
            let meta = &session.meta;
            (&meta.provider_version, &meta.provider_generation_digest)
                != (&launch.provider_version, &launch.provider_generation_digest)
        })
    }

    /// Commit a restart-recovered rollback into Hub ONLY after SQL confirmed
    /// `rollback_provider_reload` for `(rollback.target_version, rollback.target_digest)`.
    pub(crate) fn commit_restarted_provider_reload_rollback(
        &self,
        worker: &WorkerSnapshot,
        rollback: &ProviderReloadRollback,
    ) -> bool {
        let outcome = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(&worker.session_id) else {
                return false;
            };
            if self.is_followed(&worker.session_id, rollback)
                || !worker_matches_rollback(session, rollback, worker)
            {
                return false;
            }
            let abandoned = restore_session_meta_from_rollback(session, rollback);
            (session.meta.machine_id.clone(), abandoned)
        };
        let (machine, abandoned) = outcome;
        self.clear_provider_reload_rollback(&worker.session_id, &rollback.operation_id);
        tracing::warn!(
            session = %worker.session_id,
            %machine,
            version = %rollback.version,
            digest = %rollback.digest,
            abandoned_target = %rollback.target_version,
            had_active_update = abandoned.is_some(),
            "recovered interrupted Provider reload rollback for surviving worker after restart"
        );
        self.broadcast_session(&worker.session_id);
        true
    }

    /// Phase 1 of cancelling an in-progress Provider reload whose reset
    /// declaration was denied before its stop reached the Machine (or refused
    /// by Machine before any effect for `pre_effect_stop_id`).
    pub(crate) fn prepare_provider_reload_rollback(
        &self,
        session_id: &str,
        kept_worker: Option<&WorkerSnapshot>,
        expected_target: (&str, &str),
        operation: Option<&str>,
        cleared: bool,
        pre_effect_stop_id: Option<&str>,
    ) -> PrepareProviderReloadRollback {
        let plan = self.build_rollback_prepare_plan(
            session_id,
            kept_worker,
            expected_target,
            operation,
            cleared,
            pre_effect_stop_id,
        );
        match plan {
            RollbackPreparePlan::NotApplicable {
                cancelled_update,
                ended,
            } => {
                if let Some(ended) = ended {
                    self.clear_provider_reload_rollback(session_id, &ended);
                }
                self.finish_cancelled_provider_update(session_id, cancelled_update, false);
                PrepareProviderReloadRollback::NotApplicable
            }
            RollbackPreparePlan::AppliedWithoutStore {
                cancelled_update,
                ended,
            } => {
                self.clear_provider_reload_rollback(session_id, &ended);
                self.finish_cancelled_provider_update(session_id, cancelled_update, true);
                PrepareProviderReloadRollback::AppliedWithoutStore
            }
            RollbackPreparePlan::Enqueued(prepared, rx) => {
                PrepareProviderReloadRollback::Pending(prepared, rx)
            }
            RollbackPreparePlan::StoreRejected(reason) => {
                PrepareProviderReloadRollback::StoreRejected(reason)
            }
            RollbackPreparePlan::Superseded => PrepareProviderReloadRollback::Superseded,
        }
    }

    fn build_rollback_prepare_plan(
        &self,
        session_id: &str,
        kept_worker: Option<&WorkerSnapshot>,
        expected_target: (&str, &str),
        operation: Option<&str>,
        cleared: bool,
        pre_effect_stop_id: Option<&str>,
    ) -> RollbackPreparePlan {
        let (target_version, target_digest) = expected_target;
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return RollbackPreparePlan::NotApplicable {
                cancelled_update: None,
                ended: None,
            };
        };
        // No other reload begins while the session is held.
        let standing = (self.load_provider_reload_rollback(session_id)).map(|(it, ..)| it);
        if (standing.as_ref()).is_some_and(|it| Some(it.operation_id.as_str()) != operation) {
            return RollbackPreparePlan::Superseded;
        }
        let matching_rollback = standing.filter(|rollback| {
            rollback.targets(target_version, target_digest)
                && rollback.allows_rollback(pre_effect_stop_id)
        });
        let target_still_active = session.meta.provider_version == target_version
            && session.meta.provider_generation_digest == target_digest;
        let worker_kept = matching_rollback
            .as_ref()
            .zip(kept_worker)
            .is_some_and(|(rollback, worker)| worker_matches_rollback(session, rollback, worker));
        let recorded = matching_rollback.is_some();
        if let Cancel::Keep {
            end_update,
            forget_record,
        } = reload::cancel(cleared, target_still_active, recorded, worker_kept)
        {
            let cancelled_update = end_update
                .then(|| take_cancelled_update_record(session, target_version, target_digest))
                .flatten();
            return RollbackPreparePlan::NotApplicable {
                cancelled_update,
                ended: (forget_record.then(|| self.provider_reload_operation(session_id)))
                    .flatten(),
            };
        }
        let rollback = matching_rollback.expect("checked Some above");
        let Some(tx) = self.inner.store_tx.as_ref() else {
            let cancelled_update = restore_session_meta_from_rollback(session, &rollback);
            return RollbackPreparePlan::AppliedWithoutStore {
                cancelled_update,
                ended: rollback.operation_id,
            };
        };
        let mut restored = session.meta.clone();
        restored.provider_version.clone_from(&rollback.version);
        restored
            .provider_generation_digest
            .clone_from(&rollback.digest);
        restored.provider_behavior.clone_from(&rollback.behavior);
        let (ack_id, rx) = self.inner.store_acks.allocate();
        let sent = tx.send(StoreWrite::RollbackProvider {
            meta: Box::new(restored),
            expected_target_version: rollback.target_version.clone(),
            expected_target_digest: rollback.target_digest.clone(),
            ack_id: Some(ack_id),
        });
        if !sent {
            self.inner.store_acks.cancel(ack_id);
            return RollbackPreparePlan::StoreRejected("store write queue full or closed");
        }
        self.inner.provider_reload_rollbacks.lock().insert(
            session_id.to_owned(),
            ProviderReloadRollbackSlot {
                state: State {
                    commit: Commit::Confirmed,
                    undo: Undo::InFlight,
                },
                stop_attempt_confirmed: rollback.stop_command_id.clone(),
                ..ProviderReloadRollbackSlot::new(rollback.clone(), Commit::Confirmed, None)
            },
        );
        RollbackPreparePlan::Enqueued(
            Box::new(PreparedProviderReloadRollback {
                session_id: session_id.to_owned(),
                rollback,
            }),
            rx,
        )
    }

    fn clear_slot_in_flight_flags(&self, session_id: &str, rollback: &ProviderReloadRollback) {
        if let Some(slot) = self
            .inner
            .provider_reload_rollbacks
            .lock()
            .get_mut(session_id)
            && slot.rollback.operation_id == rollback.operation_id
        {
            slot.decide(reload::Command::UndoReleased);
        }
    }

    /// Phase 2a: commit a prepared rollback into Hub ONLY after SQL confirmed
    /// `Ok(true)` for the target-checked `RollbackProvider` write.
    pub(crate) fn commit_provider_reload_rollback(
        &self,
        prepared: PreparedProviderReloadRollback,
        kept_worker: &WorkerSnapshot,
    ) -> bool {
        let session_id = prepared.session_id;
        let rollback = prepared.rollback;
        let cancelled_update = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(&session_id) else {
                self.clear_slot_in_flight_flags(&session_id, &rollback);
                return false;
            };
            if self.is_followed(&session_id, &rollback)
                || !worker_matches_rollback(session, &rollback, kept_worker)
            {
                self.clear_slot_in_flight_flags(&session_id, &rollback);
                return false;
            }
            restore_session_meta_from_rollback(session, &rollback)
        };
        self.clear_provider_reload_rollback(&session_id, &rollback.operation_id);
        self.finish_cancelled_provider_update(&session_id, cancelled_update, true);
        true
    }

    /// Phase 2b: release an in-flight rollback that did not receive positive
    /// SQL confirmation (`Ok(false)`, error, timeout, or supersede).
    pub(crate) fn abort_provider_reload_rollback(
        &self,
        prepared: PreparedProviderReloadRollback,
        clear_persisted: bool,
        settle_failed_update: bool,
    ) {
        let session_id = prepared.session_id;
        let rollback = prepared.rollback;
        if clear_persisted {
            self.clear_provider_reload_rollback(&session_id, &rollback.operation_id);
        } else {
            self.clear_slot_in_flight_flags(&session_id, &rollback);
        }
        if !settle_failed_update {
            return;
        }
        let cancelled_update = {
            let mut sessions = self.inner.sessions.lock();
            sessions.get_mut(&session_id).and_then(|session| {
                (!self.is_followed(&session_id, &rollback)
                    && session.meta.provider_version == rollback.target_version
                    && session.meta.provider_generation_digest == rollback.target_digest)
                    .then(|| {
                        take_cancelled_update_record(
                            session,
                            &rollback.target_version,
                            &rollback.target_digest,
                        )
                    })
                    .flatten()
            })
        };
        self.finish_cancelled_provider_update(&session_id, cancelled_update, false);
    }

    fn finish_cancelled_provider_update(
        &self,
        session_id: &str,
        cancelled_update: Option<CancelledUpdateRecord>,
        did_rollback: bool,
    ) {
        if let Some((update, machine, provider, failed_digest)) = cancelled_update {
            let elapsed_ms = now_ms().saturating_sub(update.started_at_ms);
            tracing::warn!(
                session = %session_id,
                %machine,
                from = %update.from,
                to = %update.to,
                automatic = update.automatic,
                elapsed_ms,
                rolled_back = did_rollback,
                "Provider update cancelled; keeping surviving worker"
            );
            if update.automatic && !failed_digest.is_empty() {
                self.record_automatic_update_failure(
                    session_id,
                    &machine,
                    &provider,
                    &failed_digest,
                );
            }
            self.broadcast_session(session_id);
        } else if did_rollback {
            self.broadcast_session(session_id);
        }
    }
}

#[cfg(test)]
mod tests;
