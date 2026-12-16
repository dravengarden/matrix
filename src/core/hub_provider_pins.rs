//! Provider generation pins on sessions: auth recovery, dormant and workerless repins, missing generations, native bindings, reloads and release reconciliation.

mod reload_rollback;

use super::*;
pub(super) use reload_rollback::ProviderReloadRollbackSlot;
pub(crate) use reload_rollback::{
    CommitReconcile, PrepareProviderReloadRollback, PreparedProviderReloadRollback,
    ReloadCommitOutcome, StopAttemptOutcome, UncertainRollbackReconcile,
};
use reload_rollback::{ProviderReloadRollback, ReloadDispatchPhase, rollback_setting_key};

/// The release-transition guard needs the Hub-owned [`NamedReleaseCarry`],
/// so it stays beside the Hub rather than on the session record in `model`.
pub(crate) trait ProviderReleaseTransition {
    fn require_provider_release_transition(
        &self,
        version: &str,
        digest: &str,
        carry: Option<&NamedReleaseCarry>,
    ) -> Result<(), String>;
}

impl ProviderReleaseTransition for SessionMeta {
    fn require_provider_release_transition(
        &self,
        version: &str,
        digest: &str,
        carry: Option<&NamedReleaseCarry>,
    ) -> Result<(), String> {
        if !self.provider_account_id.is_default()
            && (self.provider_version != version || self.provider_generation_digest != digest)
            && !carry.is_some_and(|carry| {
                carry.session_id == self.id
                    && self.provider_auth_generation == Some(carry.auth_generation)
                    && carry.version == version
                    && carry.digest == digest
            })
        {
            return Err("named account release change requires a verified login transition".into());
        }
        Ok(())
    }
}

fn update_failure_key(machine_id: &str, provider: &str, digest: &str) -> String {
    format!(
        "{}{machine_id}:{provider}:{digest}",
        settings_keys::PROVIDER_UPDATE_FAILURE_PREFIX
    )
}

/// Most recent unresolved detailed crash. Sequence identity survives
/// status-only Running snapshots; Clear never reuses sequence numbers.
fn unresolved_crash_for_session(session: &super::Session) -> Option<(u64, &str)> {
    for envelope in session.log.iter().rev() {
        match &envelope.event {
            Event::TurnEnd { .. } => return None,
            Event::Lifecycle {
                status: Status::Crashed,
                detail: Some(detail),
            } => return Some((envelope.seq, detail)),
            _ => {}
        }
    }
    None
}
pub(super) fn unresolved_crash_detail_for_session(session: &super::Session) -> Option<&str> {
    unresolved_crash_for_session(session).map(|(_, detail)| detail)
}

impl Hub {
    /// Remember an unattended update that left a session crashed. The release
    /// hold is durable: a Controller restart must not let one bad release crash
    /// the next idle session.
    pub(super) fn record_automatic_update_failure(
        &self,
        session_id: &str,
        machine_id: &str,
        provider: &str,
        digest: &str,
    ) {
        self.set_setting(
            update_failure_key(machine_id, provider, digest),
            serde_json::json!(now_ms()),
        );
        self.inner
            .automatic_update_failed_sessions
            .lock()
            .insert(session_id.to_owned(), std::time::Instant::now());
    }

    /// Whether an unattended update to this exact release left a session on
    /// the Machine crashed within `window`. The update pass holds further
    /// unattended updates to it meanwhile, so one bad release cannot crash
    /// every idle session in turn.
    #[must_use]
    pub fn automatic_update_failed_within(
        &self,
        machine_id: &str,
        provider: &str,
        digest: &str,
        window: std::time::Duration,
    ) -> bool {
        let window = i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
        self.setting(&update_failure_key(machine_id, provider, digest))
            .and_then(|at| at.as_i64())
            .is_some_and(|at| now_ms().saturating_sub(at) < window)
    }

    /// Whether this session's last unattended Provider update left it crashed
    /// and nothing has happened in it since. The idle policy leaves such a
    /// session alone until it is used or opened, instead of retrying the same
    /// resume on every release while nobody is there to see it fail.
    #[must_use]
    pub fn automatic_update_failed_since_activity(&self, session_id: &str) -> bool {
        let failed_at = self
            .inner
            .automatic_update_failed_sessions
            .lock()
            .get(session_id)
            .copied();
        failed_at.is_some_and(|failed_at| {
            // Compare the recorded instants. Two elapsed() calls observe
            // different "now"s; a scheduling pause between them could lift
            // this hold even though no session activity occurred.
            self.inner
                .sessions
                .lock()
                .get(session_id)
                .is_some_and(|session| session.last_activity <= failed_at)
        })
    }

    /// Return the native id only when Codex has had a user turn in the current
    /// context generation. An id allocated by `session/new` alone has no rollout
    /// and must not be handed to `session/load` after a restart.
    #[must_use]
    /// See `provider_version_portable`.
    pub fn provider_version_changeable(&self, session_id: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .is_some_and(provider_version_portable)
    }

    pub fn agent_session_id_for_resume(&self, session_id: &str) -> Option<String> {
        let forked = self.native_fork_settled(session_id);
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        (forked || current_context_has_user_message(session))
            .then(|| session.meta.agent_session_id.clone())
            .flatten()
    }

    /// Reserve an idle session with an unresolved authentication failure for
    /// recovery after a newer compatible Service-auth generation reaches its
    /// Machine. The session deliberately retains its original auth generation:
    /// that generation owns the Provider runtime home containing the native
    /// session database and rollout. Machine credential reconciliation updates
    /// only the declared credential files in that home.
    pub fn begin_provider_auth_recovery(
        &self,
        session_id: &str,
        expected_status_revision: (Status, u64),
        expected_crash_detail: &str,
        expected_generation: u64,
        next_generation: u64,
    ) -> Result<bool, String> {
        if next_generation <= expected_generation {
            return Err("Provider auth generation must advance".to_owned());
        }
        let reserved = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(session_id)
                .ok_or_else(|| format!("unknown session {session_id:?}"))?;
            let Some((failure_seq, _)) = unresolved_crash_for_session(session) else {
                return Ok(false);
            };
            let key = format!(
                "{}{session_id}",
                settings_keys::SESSION_PROVIDER_AUTH_RECOVERY_PREFIX
            );
            let settled = self
                .setting(&key)
                .and_then(|value| serde_json::from_value::<(u64, u64)>(value).ok());
            if settled == Some((failure_seq, next_generation)) {
                return Ok(false);
            }
            if session.trash_pending
                || session.meta.trashed_at_ms.is_some()
                || session.cold_tail.is_some()
                || (session.meta.status, session.lifecycle_epoch) != expected_status_revision
                || unresolved_crash_detail_for_session(session) != Some(expected_crash_detail)
                || session.meta.provider_auth_generation != Some(expected_generation)
                || session.in_flight
                || !matches!(session.meta.status, Status::Crashed | Status::Running)
            {
                false
            } else {
                session.provider_auth_recovery_attempt = Some((failure_seq, next_generation));
                session.meta.status = Status::Starting;
                session.lifecycle_epoch = session.lifecycle_epoch.wrapping_add(1);
                true
            }
        };
        if !reserved {
            return Ok(false);
        }
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateStatus {
                session_id: session_id.to_owned(),
                status: Status::Starting,
            });
        }
        self.push(
            session_id,
            Event::Lifecycle {
                status: Status::Starting,
                detail: Some("reloading synchronized Provider credentials".to_owned()),
            },
        );
        self.broadcast_session(session_id);
        Ok(true)
    }

    /// A successful replacement's Ready transition settles the exact
    /// failure/generation, without changing the native-home generation pin.
    /// Install the receipt under the session lock before exposing Running.
    pub(super) fn observe_provider_auth_recovery_transition(
        &self,
        session: &mut super::Session,
        was: Status,
        status: Status,
    ) {
        if status == Status::Starting {
            return;
        }
        let Some(attempt) = session.provider_auth_recovery_attempt.take() else {
            return;
        };
        if was != Status::Starting || !matches!(status, Status::Running | Status::Busy) {
            return;
        }
        let key = format!(
            "{}{}",
            settings_keys::SESSION_PROVIDER_AUTH_RECOVERY_PREFIX,
            session.meta.id
        );
        let value = serde_json::json!(attempt);
        self.inner
            .settings
            .lock()
            .insert(key.clone(), value.clone());
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::PutSetting { key, value });
        }
    }

    /// Move a dormant (exited, workerless) session's binding to another
    /// installed Provider generation without starting anything. The next open
    /// launches that generation with the same native resume as an explicit
    /// reload. Refuses unless the session is still exactly `expected` and
    /// still exited, so a racing open or prompt always wins.
    pub fn repin_dormant_provider(
        &self,
        expected: &SessionMeta,
        version: &str,
        digest: &str,
        behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
        carry: Option<&NamedReleaseCarry>,
    ) -> Result<(), String> {
        self.repin_workerless_provider(expected, version, digest, behavior, false, carry)
    }

    /// A Machine rejected this session's launch because its pinned Provider
    /// generation is not installed there any more. Recorded for the Provider
    /// update pass, which moves the session to the installed release through
    /// [`Self::repin_missing_provider`]; an open or prompt cannot help it.
    pub fn note_provider_generation_missing(&self, session_id: &str) {
        let mut sessions = self.inner.sessions.lock();
        if let Some(session) = sessions.get_mut(session_id) {
            session.provider_generation_missing = true;
        }
    }

    /// Sessions whose last launch was rejected for a missing Provider generation.
    #[must_use]
    pub fn provider_generation_missing_sessions(&self) -> Vec<String> {
        self.inner
            .sessions
            .lock()
            .iter()
            .filter(|(_, session)| session.provider_generation_missing)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Forget a missing-generation note nothing can act on, so the pass stops
    /// resolving it; the next rejected launch records it again.
    pub fn clear_provider_generation_missing(&self, session_id: &str) {
        let mut sessions = self.inner.sessions.lock();
        if let Some(session) = sessions.get_mut(session_id) {
            session.provider_generation_missing = false;
        }
    }

    /// Move a session noted by [`Self::note_provider_generation_missing`] to
    /// an installed Provider generation. Like a dormant re-pin, except that a
    /// crashed session qualifies: its launch failed and nothing of it runs.
    /// Clears the note and records the move in the transcript, leaving the
    /// session exited so the next open launches the new generation.
    pub fn repin_missing_provider(
        &self,
        expected: &SessionMeta,
        version: &str,
        digest: &str,
        behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
    ) -> Result<(), String> {
        self.repin_workerless_provider(expected, version, digest, behavior, true, None)?;
        self.set_status(
            &expected.id,
            Status::Exited,
            Some(format!(
                "Provider {} is no longer installed on {}; the session now opens on {version}",
                expected.provider_version, expected.machine_id
            )),
        );
        Ok(())
    }

    /// Project a binding already committed by the guarded Store writer. This
    /// deliberately enqueues no persistence write and never starts a worker.
    pub fn project_native_binding(
        &self,
        expected: &SessionMeta,
        target: &crate::provider_account::NativeProfileReceipt,
        behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
    ) -> Result<(), String> {
        {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(&expected.id)
                .ok_or_else(|| "session no longer exists".to_owned())?;
            let meta = &mut session.meta;
            if expected.provider_account_id.is_default()
                || target.account_id != expected.provider_account_id
                || target.provider_id != expected.provider
                || expected
                    .provider_auth_generation
                    .is_none_or(|old| old >= target.generation)
                || meta.closing
                || session.in_flight
                || meta.status != Status::Exited
                || meta.owner_user_id != expected.owner_user_id
                || meta.provider_account_id != expected.provider_account_id
                || meta.provider != expected.provider
                || meta.machine_id != expected.machine_id
            {
                return Err("native binding projection scope changed".into());
            }
            // The account and Provider are verified equal above. As in the
            // durable transition, only a persistent home of the same signed
            // Provider generation keeps the conversation.
            let keeps =
                crate::account_controls::keeps_conversation_across_sign_ins(&target.provider_id)
                    && meta.provider_generation_digest == target.generation_digest;
            if meta.provider_auth_generation == Some(target.generation)
                && meta.provider_version == target.provider_version
                && meta.provider_generation_digest == target.generation_digest
                && meta.provider_behavior.as_ref() == Some(behavior)
                && (keeps || meta.agent_session_id.is_none())
            {
                return Ok(());
            }
            if meta.provider_auth_generation != expected.provider_auth_generation
                || meta.provider_version != expected.provider_version
                || meta.provider_generation_digest != expected.provider_generation_digest
            {
                return Err("native binding projection conflicts with current binding".into());
            }
            meta.provider_version.clone_from(&target.provider_version);
            meta.provider_generation_digest
                .clone_from(&target.generation_digest);
            meta.provider_auth_generation = Some(target.generation);
            meta.provider_behavior = Some(behavior.clone());
            if !keeps {
                meta.agent_session_id = None;
            }
            session.config_previews.initial = None;
            session.provider_generation_missing = false;
            session.lifecycle_epoch = session.lifecycle_epoch.wrapping_add(1);
        }
        self.clear_provider_reload_rollback(&expected.id);
        self.broadcast_session(&expected.id);
        Ok(())
    }

    pub(super) fn repin_workerless_provider(
        &self,
        expected: &SessionMeta,
        version: &str,
        digest: &str,
        behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
        after_rejected_launch: bool,
        carry: Option<&NamedReleaseCarry>,
    ) -> Result<(), String> {
        let meta = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(&expected.id)
                .ok_or_else(|| "session no longer exists".to_owned())?;
            let workerless = if after_rejected_launch {
                session.provider_generation_missing
                    && matches!(session.meta.status, Status::Exited | Status::Crashed)
            } else {
                session.meta.status == Status::Exited
            };
            if session.in_flight || !workerless {
                return Err("session is no longer dormant".to_owned());
            }
            // A managed child runs every round on the generation its call
            // claimed; the call resolves presets against exactly that one.
            if session
                .meta
                .execution_binding
                .as_ref()
                .is_some_and(|binding| binding.managed().is_some())
            {
                return Err(
                    "managed child sessions keep their Provider release until they are retired"
                        .to_owned(),
                );
            }
            if session.meta.provider != expected.provider
                || session.meta.provider_account_id != expected.provider_account_id
                || session.meta.provider_version != expected.provider_version
                || session.meta.provider_generation_digest != expected.provider_generation_digest
                || session.meta.provider_auth_generation != expected.provider_auth_generation
                || session.meta.agent_session_id != expected.agent_session_id
                || session.meta.machine_id != expected.machine_id
                || session.meta.cwd != expected.cwd
                || session.meta.execution_binding != expected.execution_binding
            {
                return Err("session changed while preparing to re-pin; try again".to_owned());
            }
            if !provider_version_portable(session) {
                return Err(
                    "a saved native session is required to change Provider version".to_owned(),
                );
            }
            session
                .meta
                .require_provider_release_transition(version, digest, carry)?;
            if session.meta.execution_binding.is_some() {
                let mut candidate = session.meta.clone();
                candidate.provider_version = version.to_owned();
                candidate.provider_generation_digest = digest.to_owned();
                candidate.provider_behavior = Some(behavior.clone());
                candidate.require_runtime_launch()?;
            }
            session.meta.provider_version = version.to_owned();
            session.meta.provider_generation_digest = digest.to_owned();
            session.meta.provider_behavior = Some(behavior.clone());
            session.provider_generation_missing = false;
            session.config_previews.initial = None;
            session.lifecycle_epoch = session.lifecycle_epoch.wrapping_add(1);
            session.meta.clone()
        };
        self.clear_provider_reload_rollback(&expected.id);
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::ReloadProvider(Box::new(meta)));
        }
        self.broadcast_session(&expected.id);
        self.rebroadcast_config_options(&expected.id);
        Ok(())
    }

    /// Reserve an idle session for an explicit Provider reload. The lock also
    /// fences prompt submission: a racing prompt either wins and rejects the
    /// reload, or stays queued until the replacement runtime is ready.
    pub fn begin_provider_reload(
        &self,
        expected: &SessionMeta,
        version: &str,
        digest: &str,
        behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
        automatic: bool,
        carry: Option<&NamedReleaseCarry>,
    ) -> Result<(), String> {
        let (rollback_key, rollback_value, resumes) = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(&expected.id)
                .ok_or_else(|| "session no longer exists".to_owned())?;
            if session.cold_tail.is_some() {
                tracing::error!(session_id = %expected.id, "Provider reload requires resident admission");
                return Err("session requires resident admission".into());
            }
            validate_provider_reload_session(
                session, expected, version, digest, behavior, automatic, carry,
            )?;
            let rollback = ProviderReloadRollback {
                operation_id: uuid::Uuid::new_v4().to_string(),
                version: session.meta.provider_version.clone(),
                digest: session.meta.provider_generation_digest.clone(),
                behavior: session.meta.provider_behavior.clone(),
                target_version: version.to_owned(),
                target_digest: digest.to_owned(),
                phase: ReloadDispatchPhase::BeforeStopAttempt,
                stop_command_id: None,
            };
            let rollback_key = rollback_setting_key(&expected.id);
            let rollback_value = serde_json::to_value(&rollback)
                .map_err(|error| format!("serializing Provider reload rollback: {error}"))?;
            let mut candidate = session.meta.clone();
            candidate.provider_update = Some(ProviderUpdate {
                from: session.meta.provider_version.clone(),
                to: version.to_owned(),
                automatic,
                started_at_ms: now_ms(),
            });
            candidate.provider_version = version.to_owned();
            candidate.provider_generation_digest = digest.to_owned();
            candidate.provider_behavior = Some(behavior.clone());
            // Auth generation owns the native runtime home. Never replace it
            // with the active installation's credential generation here.
            candidate.status = Status::Starting;
            let (commit_ack, commit_confirmed) = if let Some(tx) = self.inner.store_tx.as_ref() {
                let (ack_id, rx) = self.inner.store_acks.allocate();
                // Commit the rollback intent and target release pin in ONE
                // acknowledged store transaction BEFORE mutating Hub so the
                // target release can never persist without recovery evidence
                // under queue pressure (R2-H7).
                let sent = tx.send(StoreWrite::ReloadProviderWithRollback {
                    meta: Box::new(candidate.clone()),
                    rollback_key: rollback_key.clone(),
                    rollback_value: rollback_value.clone(),
                    ack_id: Some(ack_id),
                });
                if !sent {
                    self.inner.store_acks.cancel(ack_id);
                    return Err(
                        "session persistence queue is temporarily full; retry reload".to_owned(),
                    );
                }
                (Some(Arc::new(tokio::sync::Mutex::new(Some(rx)))), false)
            } else {
                (None, true)
            };
            session.meta = candidate;
            session.config_previews.initial = None;
            session.lifecycle_epoch = session.lifecycle_epoch.wrapping_add(1);
            self.inner.provider_reload_rollbacks.lock().insert(
                expected.id.clone(),
                ProviderReloadRollbackSlot {
                    rollback,
                    restored: false,
                    in_flight: false,
                    uncertain: false,
                    commit_ack,
                    commit_confirmed,
                    commit_failed: None,
                    commit_unknown: None,
                    commit_wake_spawned: false,
                    stop_attempt_ack: None,
                    stop_attempt_confirmed: None,
                    stop_attempt_wake_spawned: false,
                },
            );
            (
                rollback_key,
                rollback_value,
                current_context_has_user_message(session),
            )
        };
        // Mirror the rollback setting into Hub's in-memory settings cache
        // without enqueuing a second PutSetting (persistence rides inside the
        // atomic ReloadProviderWithRollback transaction above).
        self.inner
            .settings
            .lock()
            .insert(rollback_key, rollback_value);
        self.push(
            &expected.id,
            Event::Lifecycle {
                status: Status::Starting,
                detail: Some(format!(
                    "reloading Provider {} -> {version}; {}",
                    expected.provider_version,
                    if resumes {
                        "preserving native session"
                    } else {
                        "the next turn starts a fresh native session"
                    }
                )),
            },
        );
        self.broadcast_session(&expected.id);
        Ok(())
    }

    /// The delegation's launch profile is a creation-time decision, not a
    /// preference to re-resolve when its worker resumes or is replaced.
    pub fn delegation_launch(
        &self,
        session_id: &str,
    ) -> Result<Option<crate::runtime_wire::DelegationLaunchSpec>, String> {
        let key = format!("{}{session_id}", settings_keys::DELEGATION_TASK_PREFIX);
        let Some(task) = self.setting(&key) else {
            return Ok(None);
        };
        let Some(value) = task
            .as_object()
            .ok_or("Invalid persisted delegation task")?
            .get("delegation_launch")
        else {
            return Ok(None);
        };
        let launch: crate::runtime_wire::DelegationLaunchSpec =
            serde_json::from_value(value.clone())
                .map_err(|error| format!("Invalid persisted delegation launch: {error}"))?;
        if let Some(config) = &launch.codex {
            config
                .validate(crate::runtime_wire::delegation_goal::MAX_GOAL_TOKEN_BUDGET)
                .map_err(|error| error.to_string())?;
        }
        Ok(Some(launch))
    }

    fn matches_delegation_launch(&self, worker: &WorkerSnapshot) -> bool {
        self.delegation_launch(&worker.session_id)
            .is_ok_and(|expected| {
                expected.as_ref()
                    == worker
                        .launch
                        .as_ref()
                        .and_then(|launch| launch.delegation_launch.as_ref())
            })
    }

    #[cfg(test)]
    pub(crate) fn pin_test_runtime(&self, binding: &str) {
        self.configure_runtime_restrictions(Arc::new(
            crate::project_placement::RuntimeRestrictions::parse(&[binding.to_owned()]).unwrap(),
        ));
    }

    pub(crate) fn configure_runtime_restrictions(
        &self,
        policy: Arc<crate::project_placement::RuntimeRestrictions>,
    ) {
        *self.inner.runtime_restrictions.lock() = policy;
    }

    pub(crate) fn runtime_placement_allowed(&self, meta: &SessionMeta) -> bool {
        self.inner
            .runtime_restrictions
            .lock()
            .allows_vendor_request(&meta.provider, &meta.machine_id)
    }

    /// Placement is refused only until the Machine proves its egress.
    pub(crate) fn runtime_placement_awaits_evidence(&self, meta: &SessionMeta) -> bool {
        self.inner
            .runtime_restrictions
            .lock()
            .awaits_live_evidence(&meta.provider, &meta.machine_id)
    }

    /// Settle an interrupted Provider reload against the surviving native
    /// worker. The reset and write-behind persistence travel independently;
    /// after reconnect the actual owner, not an unacknowledged intent, defines
    /// the running release. Never use this to migrate native identity or home.
    /// Runs before the snapshot acceptance fence, so it applies its own
    /// placement check: a different execution binding is never adopted.
    /// Returns false when a known session with an execution binding or named
    /// provider account receives a snapshot whose launch spec does not match
    /// the session's bound execution/provider tuple.
    pub fn matches_runtime_snapshot_binding(&self, worker: &WorkerSnapshot) -> bool {
        self.snapshot_matches(worker, true)
    }

    /// Stopping a surviving worker requires its identity even after the pin moves.
    pub(crate) fn matches_stop_target(&self, worker: &WorkerSnapshot) -> bool {
        self.snapshot_matches(worker, false)
    }

    fn snapshot_matches(&self, worker: &WorkerSnapshot, require_placement: bool) -> bool {
        self.matches_runtime_agent(&worker.session_id, worker.agent_no)
            && !self.session_info(&worker.session_id).is_some_and(|info| {
                if (require_placement && !self.runtime_placement_allowed(&info.meta))
                    || !self.matches_delegation_launch(worker)
                {
                    return true;
                }
                let enforce_binding = info.meta.execution_binding.is_some()
                    || !info.meta.provider_account_id.is_default()
                    || self.is_provider_reload_pin_fenced_for_reconcile(
                        &worker.session_id,
                        &info.meta,
                    );
                let Some(launch) = worker.launch.as_ref() else {
                    return enforce_binding;
                };
                // Pins remain conditional so surviving default-account workers can
                // still reconcile their release.
                !scope_matches(None, launch.account_scope.as_ref())
                    || info.meta.active_agent_no != launch.agent_no.unwrap_or(1)
                    || launch.execution_binding != info.meta.execution_binding
                    || launch.provider != info.meta.provider
                    || launch.provider_account_id != info.meta.provider_account_id
                    || (enforce_binding
                        && (launch.provider_version != info.meta.provider_version
                            || launch.provider_generation_digest
                                != info.meta.provider_generation_digest
                            || launch.provider_auth_generation
                                != info.meta.provider_auth_generation
                            || launch.cwd != info.meta.cwd))
            })
    }

    /// Frame identity is admitted before any account or turn effect.
    pub fn matches_runtime_agent(&self, session_id: &str, agent_no: Option<u32>) -> bool {
        let sessions = self.inner.sessions.lock();
        let active = sessions
            .get(session_id)
            .map_or(1, |session| session.meta.active_agent_no);
        agent_no.unwrap_or(1) == active && !self.agent_advance_reserved(session_id)
    }

    /// True when `worker` is a broker-only placeholder for a session still
    /// awaiting its real connected owner during startup reconciliation.
    pub fn is_reconciling_runtime_placeholder(&self, worker: &WorkerSnapshot) -> bool {
        !worker.has_connected_owner()
            && self
                .inner
                .runtime_reconciliation
                .lock()
                .contains(&worker.session_id)
    }

    pub fn reconcile_provider_release(&self, worker: &WorkerSnapshot) {
        self.reconcile_provider_release_with_carry(worker, None);
    }

    pub(crate) fn reconcile_provider_release_with_carry(
        &self,
        worker: &WorkerSnapshot,
        verified: Option<(&SessionMeta, &NamedReleaseCarry)>,
    ) {
        if !self.matches_runtime_agent(&worker.session_id, worker.agent_no)
            || !self.matches_delegation_launch(worker)
        {
            return;
        }
        // Only a worker that still runs defines the release. An exited worker's
        // stale launch would undo a dormant re-pin, which the next open then
        // re-pins again, every time the Machine restates its snapshots.
        let Some(launch) = worker.launch.as_ref().filter(|launch| {
            worker.has_connected_owner()
                && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                && !launch.provider_generation_digest.is_empty()
        }) else {
            return;
        };
        let reconciled = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(&worker.session_id) else {
                return;
            };
            // Only the exact row admitted under the account lock can be restored.
            // Explicit reloads retain exclusive ownership of their rollback.
            if let Some((expected, _)) = verified
                && (self.has_provider_reload_rollback(&worker.session_id)
                    || session.meta.provider_update.is_some()
                    || session.meta.machine_id != expected.machine_id
                    || session.meta.owner_user_id != expected.owner_user_id
                    || session.meta.provider_version != expected.provider_version
                    || session.meta.provider_generation_digest
                        != expected.provider_generation_digest
                    || session.meta.provider_behavior != expected.provider_behavior
                    || session.meta.system != expected.system)
            {
                return;
            }
            // R3-H5: apply the durable StopAttempted / uncertain rollback phase
            // fence to default-account reconciliation as well so a still-live
            // old worker never rewrites the pin while Machine may already be
            // processing the reset.
            if self.is_provider_reload_pin_fenced_for_reconcile(&worker.session_id, &session.meta) {
                return;
            }
            if !self.runtime_placement_allowed(&session.meta)
                || session.meta.active_agent_no != launch.agent_no.unwrap_or(1)
                || session.meta.provider != launch.provider
                || session.meta.provider_account_id != launch.provider_account_id
                || session
                    .meta
                    .require_provider_release_transition(
                        &launch.provider_version,
                        &launch.provider_generation_digest,
                        verified.map(|(_, carry)| carry),
                    )
                    .is_err()
                || session.meta.require_runtime_launch().is_err()
                || session.meta.cwd != launch.cwd
                || session.meta.execution_binding != launch.execution_binding
                || session.meta.provider_auth_generation != launch.provider_auth_generation
                || session.meta.agent_session_id.is_none()
                || session.meta.agent_session_id != worker.agent_session_id
                || session.meta.provider_generation_digest.is_empty()
                || (session.meta.provider_generation_digest == launch.provider_generation_digest
                    && session.meta.provider_version == launch.provider_version)
            {
                return;
            }
            session
                .meta
                .provider_version
                .clone_from(&launch.provider_version);
            session
                .meta
                .provider_generation_digest
                .clone_from(&launch.provider_generation_digest);
            session
                .meta
                .provider_behavior
                .clone_from(&launch.provider_behavior);
            let abandoned_update = session.meta.provider_update.take();
            (session.meta.clone(), abandoned_update)
        };
        let (reconciled, abandoned_update) = reconciled;
        self.clear_provider_reload_rollback(&worker.session_id);
        if let Some(update) = abandoned_update {
            let elapsed_ms = now_ms().saturating_sub(update.started_at_ms);
            tracing::warn!(
                session = %worker.session_id,
                machine = %reconciled.machine_id,
                from = %update.from,
                to = %update.to,
                automatic = update.automatic,
                elapsed_ms,
                reconciled_version = %reconciled.provider_version,
                "Provider update abandoned after reconciling surviving worker"
            );
        }
        tracing::warn!(session = %worker.session_id, version = %reconciled.provider_version,
            digest = %reconciled.provider_generation_digest,
            "reconciled interrupted Provider reload with surviving native worker");
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::ReloadProvider(Box::new(reconciled)));
        }
        self.broadcast_session(&worker.session_id);
    }
}

fn validate_provider_reload_session(
    session: &Session,
    expected: &SessionMeta,
    version: &str,
    digest: &str,
    behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
    automatic: bool,
    carry: Option<&NamedReleaseCarry>,
) -> Result<(), String> {
    if session
        .meta
        .execution_binding
        .as_ref()
        .is_some_and(|binding| binding.managed().is_some())
    {
        return Err(
            "managed child sessions keep their Provider release until they are retired".to_owned(),
        );
    }
    if session.in_flight || matches!(session.meta.status, Status::Busy | Status::Starting) {
        return Err(
            "wait for the current turn to finish before loading a new Provider version".to_owned(),
        );
    }
    if session.meta.provider != expected.provider
        || session.meta.provider_account_id != expected.provider_account_id
        || session.meta.status != expected.status
        || session.meta.provider_version != expected.provider_version
        || session.meta.provider_generation_digest != expected.provider_generation_digest
        || session.meta.provider_auth_generation != expected.provider_auth_generation
        || session.meta.agent_session_id != expected.agent_session_id
        || session.meta.machine_id != expected.machine_id
        || session.meta.cwd != expected.cwd
        || session.meta.execution_binding != expected.execution_binding
    {
        return Err("session changed while preparing reload; try again".to_owned());
    }
    if !provider_version_portable(session) {
        return Err(
            "a saved native session is required to reload a new Provider version".to_owned(),
        );
    }
    if automatic
        && session.meta.status != Status::Exited
        && session.worker_background.worker_pins() != Some(0)
    {
        return Err("session has background work in progress".to_owned());
    }
    session
        .meta
        .require_provider_release_transition(version, digest, carry)?;
    if session.meta.execution_binding.is_some() {
        let mut candidate = session.meta.clone();
        candidate.provider_version = version.to_owned();
        candidate.provider_generation_digest = digest.to_owned();
        candidate.provider_behavior = Some(behavior.clone());
        candidate.require_runtime_launch()?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn default_account_snapshot_with_another_agent_identity_is_rejected() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![super::runtime_reconciliation_tests::restored_busy(
        "fixture",
    )]);
    let mut worker = crate::remote_runtime::tests::snapshot("fixture");
    assert!(hub.matches_runtime_snapshot_binding(&worker));
    worker.launch.as_mut().unwrap().provider = "claude-code".into();
    assert!(!hub.matches_runtime_snapshot_binding(&worker));
}

fn scope_matches(
    expected: Option<&crate::machine_protocol::account_scope::Scope>,
    actual: Option<&crate::machine_protocol::account_scope::Scope>,
) -> bool {
    expected == actual
}

#[test]
fn worker_backend_declaration_matches_pins() {
    use crate::machine_protocol::account_scope::Scope;
    use cowboy_provider_sdk::backend::Custody;
    let native = Scope {
        backend_id: "claude-code.anthropic".into(),
        custody: Custody::MachineNative,
    };
    let mut other = native.clone();
    other.custody = Custody::Portable;
    assert!(scope_matches(None, None));
    assert!(scope_matches(Some(&native), Some(&native)));
    assert!(!scope_matches(Some(&native), None));
    assert!(!scope_matches(None, Some(&native)));
    assert!(!scope_matches(Some(&native), Some(&other)));
    other.custody = native.custody;
    other.backend_id = "claude-code.deepseek".into();
    assert!(!scope_matches(Some(&native), Some(&other)));
}
