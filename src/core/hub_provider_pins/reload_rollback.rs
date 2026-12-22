//! Durable pre-reload rollback state, atomic commit confirmation, stop-attempt
//! phase persistence, restart recovery, and uncertain-timeout reconciliation
//! for [`Hub`] Provider reloads.

use super::*;

/// Dispatch progress of a Provider reload, persisted inside the durable
/// rollback setting so restart recovery never rolls back a reset after its
/// `StopSession` may already have reached the Machine (R2-H1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReloadDispatchPhase {
    /// Target pin + rollback intent committed; no `StopSession("reset-...")`
    /// has been written to the Machine yet.
    #[default]
    BeforeStopAttempt,
    /// A `StopSession("reset-...")` for `stop_command_id` was durably marked
    /// before socket write. Restart recovery must not roll back without an
    /// explicit pre-effect refusal from Machine for that exact command ID.
    StopAttempted,
}

/// Pre-reload release state captured by [`Hub::begin_provider_reload`] so a
/// reset cancelled before its stop leaves (or interrupted by a Controller
/// restart before the replacement runs) can restore the surviving worker's
/// exact binding.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProviderReloadRollback {
    #[serde(default)]
    pub(super) operation_id: String,
    pub(super) version: String,
    pub(super) digest: String,
    pub(super) behavior: Option<cowboy_provider_sdk::ProviderBehaviorContract>,
    pub(super) target_version: String,
    pub(super) target_digest: String,
    #[serde(default)]
    pub(super) phase: ReloadDispatchPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stop_command_id: Option<String>,
}

impl ProviderReloadRollback {
    pub(crate) fn target_version(&self) -> &str {
        &self.target_version
    }

    pub(crate) fn target_digest(&self) -> &str {
        &self.target_digest
    }

    /// Whether a rollback is safe for this dispatch phase. Once a stop was
    /// attempted, rollback requires an explicit pre-effect Machine refusal
    /// correlated to that exact `stop_command_id` (R2-H1, R2-M4).
    pub(crate) fn allows_rollback(&self, pre_effect_stop_id: Option<&str>) -> bool {
        match self.phase {
            ReloadDispatchPhase::BeforeStopAttempt => true,
            ReloadDispatchPhase::StopAttempted => {
                pre_effect_stop_id.is_some()
                    && self.stop_command_id.as_deref() == pre_effect_stop_id
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(in crate::core) struct ProviderReloadRollbackSlot {
    pub(super) rollback: ProviderReloadRollback,
    /// `true` only when hydrated from durable settings after a Controller
    /// restart; live reloads always start with `restored: false` so restart
    /// recovery never mistakes a live reload for an interrupted one (R3-H4).
    pub(super) restored: bool,
    pub(super) in_flight: bool,
    pub(super) uncertain: bool,
    pub(super) commit_ack: Option<Arc<tokio::sync::Mutex<Option<hub_managed_calls::StoreAckRx>>>>,
    pub(super) commit_confirmed: bool,
    pub(super) commit_failed: Option<String>,
    pub(super) commit_unknown: Option<String>,
    pub(super) commit_wake_spawned: bool,
    pub(super) stop_attempt_ack: Option<(
        String,
        Arc<tokio::sync::Mutex<Option<hub_managed_calls::StoreAckRx>>>,
    )>,
    pub(super) stop_attempt_confirmed: Option<String>,
    pub(super) stop_attempt_wake_spawned: bool,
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
    /// revert Hub in-memory.
    DefinitivelyRejected(String),
    /// Ambiguous store/transport error or dropped ack where SQL may have
    /// committed and lost the reply; caller MUST reconcile by durable
    /// `operation_id` before reverting Hub (R3-H8).
    Unknown {
        rollback_key: String,
        reason: String,
    },
}

/// Outcome of reconciling an ambiguous reload commit write against live SQL
/// by durable `operation_id` (R3-H8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitReconcile {
    Confirmed,
    NotCommitted,
    Superseded,
}

/// Outcome of durably marking `ReloadDispatchPhase::StopAttempted` via a single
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
        clear_rollback: bool,
    },
    AppliedWithoutStore {
        cancelled_update: Option<CancelledUpdateRecord>,
    },
    Enqueued(
        Box<PreparedProviderReloadRollback>,
        hub_managed_calls::StoreAckRx,
    ),
    StoreRejected(&'static str),
}

impl Hub {
    pub(crate) fn clear_provider_reload_rollback(&self, session_id: &str) {
        self.inner
            .provider_reload_rollbacks
            .lock()
            .remove(session_id);
        let key = rollback_setting_key(session_id);
        if self.setting(&key).is_some() {
            self.set_setting(key, serde_json::Value::Null);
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
            .is_some_and(|slot| slot.in_flight || slot.uncertain)
    }

    pub(crate) fn rollback_setting_key(session_id: &str) -> String {
        rollback_setting_key(session_id)
    }

    pub(super) fn is_provider_reload_pin_fenced_for_reconcile(
        &self,
        session_id: &str,
        meta: &SessionMeta,
    ) -> bool {
        let Some((rollback, in_flight, uncertain, _restored)) =
            self.load_provider_reload_rollback(session_id)
        else {
            return false;
        };
        rollback.target_version == meta.provider_version
            && rollback.target_digest == meta.provider_generation_digest
            && (in_flight || uncertain || rollback.phase == ReloadDispatchPhase::StopAttempted)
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
        let commit_ack = {
            let rollbacks = self.inner.provider_reload_rollbacks.lock();
            let Some(slot) = rollbacks.get(session_id).filter(|slot| {
                slot.rollback.target_version == target_version
                    && slot.rollback.target_digest == target_digest
            }) else {
                return ReloadCommitOutcome::Confirmed;
            };
            if slot.commit_confirmed {
                return ReloadCommitOutcome::Confirmed;
            }
            if let Some(reason) = &slot.commit_failed {
                return ReloadCommitOutcome::DefinitivelyRejected(reason.clone());
            }
            if let Some(reason) = &slot.commit_unknown {
                return ReloadCommitOutcome::Unknown {
                    rollback_key: rollback_setting_key(session_id),
                    reason: reason.clone(),
                };
            }
            slot.commit_ack.clone()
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
            let Some(slot) = rollbacks.get(session_id).filter(|slot| {
                slot.rollback.target_version == target_version
                    && slot.rollback.target_digest == target_digest
            }) else {
                return ReloadCommitOutcome::Confirmed;
            };
            if slot.commit_confirmed {
                return ReloadCommitOutcome::Confirmed;
            }
            if let Some(reason) = &slot.commit_failed {
                return ReloadCommitOutcome::DefinitivelyRejected(reason.clone());
            }
            if let Some(reason) = &slot.commit_unknown {
                return ReloadCommitOutcome::Unknown {
                    rollback_key: rollback_setting_key(session_id),
                    reason: reason.clone(),
                };
            }
        }
        let Some(mut rx) = rx_guard.take() else {
            return ReloadCommitOutcome::Confirmed;
        };
        match tokio::time::timeout(timeout, &mut rx).await {
            Ok(outcome) => {
                drop(rx_guard);
                self.record_commit_ack_outcome(session_id, target_version, target_digest, outcome)
            }
            Err(_) => {
                *rx_guard = Some(rx);
                drop(rx_guard);
                if let Some(wake) = wake {
                    let should_spawn = {
                        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
                        if let Some(slot) = rollbacks.get_mut(session_id).filter(|slot| {
                            slot.rollback.target_version == target_version
                                && slot.rollback.target_digest == target_digest
                                && !slot.commit_wake_spawned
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
                        let target_version = target_version.to_owned();
                        let target_digest = target_digest.to_owned();
                        tokio::spawn(async move {
                            let mut guard = commit_ack.lock().await;
                            if let Some(rx) = guard.take() {
                                let outcome = rx.await;
                                drop(guard);
                                let _ = hub.record_commit_ack_outcome(
                                    &session_id,
                                    &target_version,
                                    &target_digest,
                                    outcome,
                                );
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
        target_version: &str,
        target_digest: &str,
        outcome: Result<Result<bool, String>, tokio::sync::oneshot::error::RecvError>,
    ) -> ReloadCommitOutcome {
        match outcome {
            Ok(Ok(true)) => {
                if let Some(slot) = self
                    .inner
                    .provider_reload_rollbacks
                    .lock()
                    .get_mut(session_id)
                    && slot.rollback.target_version == target_version
                    && slot.rollback.target_digest == target_digest
                {
                    slot.commit_confirmed = true;
                    slot.commit_unknown = None;
                }
                ReloadCommitOutcome::Confirmed
            }
            Ok(Ok(false)) => {
                let reason = "atomic Provider reload transaction did not apply".to_owned();
                if let Some(slot) = self
                    .inner
                    .provider_reload_rollbacks
                    .lock()
                    .get_mut(session_id)
                    && slot.rollback.target_version == target_version
                    && slot.rollback.target_digest == target_digest
                {
                    slot.commit_failed = Some(reason.clone());
                }
                ReloadCommitOutcome::DefinitivelyRejected(reason)
            }
            Ok(Err(error)) => {
                if let Some(slot) = self
                    .inner
                    .provider_reload_rollbacks
                    .lock()
                    .get_mut(session_id)
                    && slot.rollback.target_version == target_version
                    && slot.rollback.target_digest == target_digest
                {
                    slot.commit_unknown = Some(error.clone());
                }
                ReloadCommitOutcome::Unknown {
                    rollback_key: rollback_setting_key(session_id),
                    reason: error,
                }
            }
            Err(_) => {
                let reason = "store writer dropped Provider reload acknowledgment".to_owned();
                if let Some(slot) = self
                    .inner
                    .provider_reload_rollbacks
                    .lock()
                    .get_mut(session_id)
                    && slot.rollback.target_version == target_version
                    && slot.rollback.target_digest == target_digest
                {
                    slot.commit_unknown = Some(reason.clone());
                }
                ReloadCommitOutcome::Unknown {
                    rollback_key: rollback_setting_key(session_id),
                    reason,
                }
            }
        }
    }

    /// Reconcile an ambiguous `ReloadProviderWithRollback` store error against
    /// the authoritative SQL `(sessions, settings)` state by durable
    /// `operation_id` before deciding whether to proceed or revert Hub (R3-H8).
    pub(crate) fn reconcile_provider_reload_commit_from_store(
        &self,
        session_id: &str,
        expected_target: (&str, &str),
        durable_version: &str,
        durable_digest: &str,
        durable_setting: Option<&serde_json::Value>,
    ) -> CommitReconcile {
        let (target_version, target_digest) = expected_target;
        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
        let Some(slot) = rollbacks.get_mut(session_id).filter(|slot| {
            slot.rollback.target_version == target_version
                && slot.rollback.target_digest == target_digest
        }) else {
            return CommitReconcile::Superseded;
        };
        let setting_op = durable_setting
            .and_then(|v| v.get("operation_id"))
            .and_then(serde_json::Value::as_str);
        let op_matches = !slot.rollback.operation_id.is_empty()
            && setting_op == Some(slot.rollback.operation_id.as_str());
        if durable_version == target_version && durable_digest == target_digest && op_matches {
            slot.commit_confirmed = true;
            slot.commit_unknown = None;
            return CommitReconcile::Confirmed;
        }
        if durable_version == slot.rollback.version
            && durable_digest == slot.rollback.digest
            && !op_matches
        {
            slot.commit_unknown = None;
            slot.commit_failed = Some(
                "reconciled against SQL: Provider reload transaction did not commit".to_owned(),
            );
            return CommitReconcile::NotCommitted;
        }
        CommitReconcile::Superseded
    }

    /// Durably persist `ReloadDispatchPhase::StopAttempted` together with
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
        let Some((rollback, in_flight, _uncertain, _restored)) =
            self.load_provider_reload_rollback(session_id)
        else {
            return StopAttemptOutcome::Confirmed;
        };
        if in_flight {
            return StopAttemptOutcome::DefinitivelyRejected(
                "Provider reload rollback is already in flight".to_owned(),
            );
        }
        if rollback.phase == ReloadDispatchPhase::StopAttempted {
            return StopAttemptOutcome::Confirmed;
        }
        let existing_ack = {
            let rollbacks = self.inner.provider_reload_rollbacks.lock();
            if let Some(slot) = rollbacks.get(session_id)
                && slot.rollback.target_version == rollback.target_version
                && slot.rollback.target_digest == rollback.target_digest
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
            ReloadCommitOutcome::DefinitivelyRejected(error) => {
                return StopAttemptOutcome::DefinitivelyRejected(error);
            }
            ReloadCommitOutcome::Unknown { reason, .. } => {
                return StopAttemptOutcome::PendingRetry {
                    queue_full: false,
                    reason,
                };
            }
        }
        let mut updated = rollback.clone();
        updated.phase = ReloadDispatchPhase::StopAttempted;
        updated.stop_command_id = Some(stop_command_id.to_owned());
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
            self.record_local_stop_attempt_without_store(
                session_id,
                stop_command_id,
                key,
                value,
                updated,
            );
            return StopAttemptOutcome::Confirmed;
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
            && slot.rollback.target_version == updated.target_version
            && slot.rollback.target_digest == updated.target_digest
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
    ) {
        self.inner.settings.lock().insert(key, value);
        self.inner.provider_reload_rollbacks.lock().insert(
            session_id.to_owned(),
            ProviderReloadRollbackSlot {
                rollback: updated,
                restored: false,
                in_flight: false,
                uncertain: false,
                commit_ack: None,
                commit_confirmed: true,
                commit_failed: None,
                commit_unknown: None,
                commit_wake_spawned: false,
                stop_attempt_ack: None,
                stop_attempt_confirmed: Some(stop_command_id.to_owned()),
                stop_attempt_wake_spawned: false,
            },
        );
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
        let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
        if let Some(slot) = rollbacks.get_mut(session_id)
            && slot.rollback.target_version == updated.target_version
            && slot.rollback.target_digest == updated.target_digest
        {
            slot.stop_attempt_ack = Some((stop_command_id.to_owned(), Arc::clone(&ack)));
            slot.stop_attempt_wake_spawned = false;
        } else {
            rollbacks.insert(
                session_id.to_owned(),
                ProviderReloadRollbackSlot {
                    rollback: rollback.clone(),
                    restored: false,
                    in_flight: false,
                    uncertain: false,
                    commit_ack: None,
                    commit_confirmed: true,
                    commit_failed: None,
                    commit_unknown: None,
                    commit_wake_spawned: false,
                    stop_attempt_ack: Some((stop_command_id.to_owned(), Arc::clone(&ack))),
                    stop_attempt_confirmed: None,
                    stop_attempt_wake_spawned: false,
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
                slot.rollback.target_version == updated.target_version
                    && slot.rollback.target_digest == updated.target_digest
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
                && slot.rollback.target_version == updated.target_version
                && slot.rollback.target_digest == updated.target_digest
            {
                slot.stop_attempt_ack = None;
                slot.stop_attempt_wake_spawned = false;
            }
        };
        match outcome {
            Ok(Ok(true)) => {
                self.inner
                    .settings
                    .lock()
                    .insert(key.to_owned(), value.clone());
                let mut rollbacks = self.inner.provider_reload_rollbacks.lock();
                if let Some(slot) = rollbacks.get_mut(session_id)
                    && slot.rollback.target_version == updated.target_version
                    && slot.rollback.target_digest == updated.target_digest
                {
                    slot.rollback = updated.clone();
                    slot.stop_attempt_confirmed = Some(stop_command_id.to_owned());
                    slot.stop_attempt_ack = None;
                    slot.stop_attempt_wake_spawned = false;
                }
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
    ) -> Option<(ProviderReloadRollback, bool, bool, bool)> {
        if let Some(slot) = self
            .inner
            .provider_reload_rollbacks
            .lock()
            .get(session_id)
            .cloned()
        {
            return Some((slot.rollback, slot.in_flight, slot.uncertain, slot.restored));
        }
        let value = self.setting(&rollback_setting_key(session_id))?;
        serde_json::from_value::<ProviderReloadRollback>(value)
            .ok()
            .map(|rollback| (rollback, false, false, true))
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
            .filter(|slot| slot.in_flight || slot.uncertain)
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
            .filter(|slot| slot.uncertain)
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
            && slot.rollback.target_version == prepared.rollback.target_version
            && slot.rollback.target_digest == prepared.rollback.target_digest
        {
            slot.in_flight = true;
            slot.uncertain = true;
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
        let setting_matches_op = !rollback.operation_id.is_empty()
            && durable_setting
                .and_then(|value| value.get("operation_id"))
                .and_then(serde_json::Value::as_str)
                == Some(rollback.operation_id.as_str());
        if durable_version == rollback.target_version && durable_digest == rollback.target_digest {
            return UncertainRollbackReconcile::StillPendingInStore;
        }
        let outcome = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(&worker.session_id) else {
                return UncertainRollbackReconcile::Superseded;
            };
            let auth_matches = session.meta.provider_account_id.is_default()
                || session.meta.provider_auth_generation == durable_auth_generation;
            if auth_matches
                && !setting_matches_op
                && durable_version == rollback.version
                && durable_digest == rollback.digest
                && worker_matches_rollback(session, &rollback, worker)
            {
                Some(restore_session_meta_from_rollback(session, &rollback))
            } else {
                None
            }
        };
        if let Some(cancelled_update) = outcome {
            self.clear_provider_reload_rollback(&worker.session_id);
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
    /// reset frame ever reached Machine; R2-H7).
    pub(crate) fn rollback_uncommitted_provider_reload(
        &self,
        session_id: &str,
        expected_target: (&str, &str),
    ) -> bool {
        let (target_version, target_digest) = expected_target;
        let Some((rollback, _, _, _)) = self.load_provider_reload_rollback(session_id) else {
            return false;
        };
        if rollback.target_version != target_version || rollback.target_digest != target_digest {
            return false;
        }
        let cancelled_update = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return false;
            };
            if session.meta.provider_version != target_version
                || session.meta.provider_generation_digest != target_digest
            {
                return false;
            }
            restore_session_meta_from_rollback(session, &rollback)
        };
        self.inner
            .provider_reload_rollbacks
            .lock()
            .remove(session_id);
        self.inner
            .settings
            .lock()
            .remove(&rollback_setting_key(session_id));
        self.finish_cancelled_provider_update(session_id, cancelled_update, true);
        true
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
        let (rollback, in_flight, uncertain, restored) =
            self.load_provider_reload_rollback(&worker.session_id)?;
        if !restored
            || in_flight
            || uncertain
            || rollback.phase != ReloadDispatchPhase::BeforeStopAttempt
        {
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
            if !worker_matches_rollback(session, rollback, worker) {
                return false;
            }
            let abandoned = restore_session_meta_from_rollback(session, rollback);
            (session.meta.machine_id.clone(), abandoned)
        };
        let (machine, abandoned) = outcome;
        self.clear_provider_reload_rollback(&worker.session_id);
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
        cleared: bool,
        pre_effect_stop_id: Option<&str>,
    ) -> PrepareProviderReloadRollback {
        let (target_version, target_digest) = expected_target;
        let matching_rollback = self
            .load_provider_reload_rollback(session_id)
            .map(|(rollback, _, _, _)| rollback)
            .filter(|rollback| {
                rollback.target_version == target_version
                    && rollback.target_digest == target_digest
                    && rollback.allows_rollback(pre_effect_stop_id)
            });
        let plan = self.build_rollback_prepare_plan(
            session_id,
            kept_worker,
            expected_target,
            cleared,
            matching_rollback,
        );
        match plan {
            RollbackPreparePlan::NotApplicable {
                cancelled_update,
                clear_rollback,
            } => {
                if clear_rollback {
                    self.clear_provider_reload_rollback(session_id);
                }
                self.finish_cancelled_provider_update(session_id, cancelled_update, false);
                PrepareProviderReloadRollback::NotApplicable
            }
            RollbackPreparePlan::AppliedWithoutStore { cancelled_update } => {
                self.clear_provider_reload_rollback(session_id);
                self.finish_cancelled_provider_update(session_id, cancelled_update, true);
                PrepareProviderReloadRollback::AppliedWithoutStore
            }
            RollbackPreparePlan::Enqueued(prepared, rx) => {
                PrepareProviderReloadRollback::Pending(prepared, rx)
            }
            RollbackPreparePlan::StoreRejected(reason) => {
                PrepareProviderReloadRollback::StoreRejected(reason)
            }
        }
    }

    fn build_rollback_prepare_plan(
        &self,
        session_id: &str,
        kept_worker: Option<&WorkerSnapshot>,
        expected_target: (&str, &str),
        cleared: bool,
        matching_rollback: Option<ProviderReloadRollback>,
    ) -> RollbackPreparePlan {
        let (target_version, target_digest) = expected_target;
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return RollbackPreparePlan::NotApplicable {
                cancelled_update: None,
                clear_rollback: false,
            };
        };
        let target_still_active = session.meta.provider_version == target_version
            && session.meta.provider_generation_digest == target_digest;
        let can_rollback = !cleared
            && target_still_active
            && matching_rollback
                .as_ref()
                .zip(kept_worker)
                .is_some_and(|(rollback, worker)| {
                    worker_matches_rollback(session, rollback, worker)
                });
        if !can_rollback {
            let cancelled_update = target_still_active
                .then(|| take_cancelled_update_record(session, target_version, target_digest))
                .flatten();
            return RollbackPreparePlan::NotApplicable {
                cancelled_update,
                clear_rollback: matching_rollback.is_some() && target_still_active,
            };
        }
        let rollback = matching_rollback.expect("checked Some above");
        let Some(tx) = self.inner.store_tx.as_ref() else {
            let cancelled_update = restore_session_meta_from_rollback(session, &rollback);
            return RollbackPreparePlan::AppliedWithoutStore { cancelled_update };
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
                rollback: rollback.clone(),
                restored: false,
                in_flight: true,
                uncertain: false,
                commit_ack: None,
                commit_confirmed: true,
                commit_failed: None,
                commit_unknown: None,
                commit_wake_spawned: false,
                stop_attempt_ack: None,
                stop_attempt_confirmed: rollback.stop_command_id.clone(),
                stop_attempt_wake_spawned: false,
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
            && slot.rollback.target_version == rollback.target_version
            && slot.rollback.target_digest == rollback.target_digest
        {
            slot.in_flight = false;
            slot.uncertain = false;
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
            if !worker_matches_rollback(session, &rollback, kept_worker) {
                self.clear_slot_in_flight_flags(&session_id, &rollback);
                return false;
            }
            restore_session_meta_from_rollback(session, &rollback)
        };
        self.clear_provider_reload_rollback(&session_id);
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
            self.clear_provider_reload_rollback(&session_id);
        } else {
            self.clear_slot_in_flight_flags(&session_id, &rollback);
        }
        if !settle_failed_update {
            return;
        }
        let cancelled_update = {
            let mut sessions = self.inner.sessions.lock();
            sessions.get_mut(&session_id).and_then(|session| {
                (session.meta.provider_version == rollback.target_version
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
