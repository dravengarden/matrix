//! Stopping a session's previous worker before a reset or hibernation
//! replaces it, and the fence a reset leaves when that stop is unconfirmed.

use super::*;
use std::collections::VecDeque;

const MAX_COMPLETED_RESET_OUTCOMES: usize = 256;

/// Replacement declaration staged by an `adopt_only` `EnsureSession` ahead of
/// its correlated `StopSession("reset-...")`. Kept strictly separate from live
/// `Broker::sessions` so neither a rollout cutover nor a default-account worker
/// snapshot can observe or overwrite the staged target before the reset stop
/// executes (R3-H6).
#[derive(Clone, Debug)]
pub(super) struct StagedResetDeclaration {
    pub(super) session: StartSession,
    pub(super) seq: u64,
}

#[derive(Clone, Debug)]
pub(super) struct RecordedResetOutcome {
    pub(super) incumbent_epoch: Option<String>,
    pub(super) accepted: bool,
    pub(super) took_effect: bool,
    pub(super) reason: Option<String>,
}

#[derive(Default)]
pub(super) struct CompletedResetOutcomes {
    entries: HashMap<(String, String), RecordedResetOutcome>,
    order: VecDeque<(String, String)>,
}

impl CompletedResetOutcomes {
    pub(super) fn get(&self, session_id: &str, command_id: &str) -> Option<&RecordedResetOutcome> {
        self.entries
            .get(&(session_id.to_owned(), command_id.to_owned()))
    }

    pub(super) fn record(
        &mut self,
        session_id: String,
        command_id: String,
        outcome: RecordedResetOutcome,
    ) {
        let key = (session_id, command_id);
        if let std::collections::hash_map::Entry::Occupied(mut entry) =
            self.entries.entry(key.clone())
        {
            entry.insert(outcome);
            return;
        }
        if self.order.len() >= MAX_COMPLETED_RESET_OUTCOMES
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, outcome);
    }
}

fn live_worker_matches_adopt(live: &StartSession, incoming: &StartSession) -> bool {
    live.provider == incoming.provider
        && live.provider_version == incoming.provider_version
        && live.provider_generation_digest == incoming.provider_generation_digest
        && live.provider_account_id == incoming.provider_account_id
        && live.provider_auth_generation == incoming.provider_auth_generation
        && live.provider_credential_auth_generation == incoming.provider_credential_auth_generation
        && live.cwd == incoming.cwd
        && live.execution_binding == incoming.execution_binding
        && live.mcp_plan == incoming.mcp_plan
        && live.system == incoming.system
        && live.cache_protection == incoming.cache_protection
        && live.agent_session_id == incoming.agent_session_id
}

fn adopt_completes_live_worker(
    existing_declared: Option<&StartSession>,
    worker: &WorkerSnapshot,
    incoming: &StartSession,
) -> bool {
    let needs_completion = match existing_declared {
        None => true,
        Some(declared) => !mcp_launch::relaunchable(declared) && mcp_launch::relaunchable(incoming),
    };
    needs_completion
        && worker
            .launch
            .as_ref()
            .is_none_or(|live| live_worker_matches_adopt(live, incoming))
}

impl Broker {
    pub(super) async fn force_recycle_failed_start(&self, session_id: &str) -> bool {
        self.stop_reserved_worker(session_id, false).await
    }

    pub(super) async fn stop_reserved_worker(&self, session_id: &str, hibernating: bool) -> bool {
        self.route_worker(
            session_id,
            WorkerCommand::Stop {
                command_id: if hibernating {
                    format!("hibernate-stop-{session_id}")
                } else {
                    format!("failed-start-stop-{session_id}")
                },
            },
        );
        if self.args.spawn_mode == SpawnMode::SystemdUser {
            let unit = format!(
                "{}.service",
                worker_unit_name(&self.args.socket, session_id)
            );
            let exited = hibernating && self.await_hibernation_exit(session_id, &unit).await;
            if !exited && !self.stop_systemd_worker(session_id, &unit).await {
                return false;
            }
        } else {
            let workers = Arc::clone(&self.direct_worker_pids);
            let pid = workers.lock().get(session_id).copied();
            if let Some(pid) = pid
                && !enforce_direct_worker_exit(
                    workers,
                    session_id.to_owned(),
                    pid,
                    DIRECT_WORKER_GRACEFUL_STOP_TIMEOUT,
                    DIRECT_WORKER_TERM_TIMEOUT,
                    DIRECT_WORKER_KILL_TIMEOUT,
                )
                .await
            {
                tracing::error!(session = %session_id, pid, "failed-start direct worker remained owned after KILL timeout");
                self.cancelled_sessions.lock().insert(session_id.to_owned());
                return false;
            }
        }
        // A live Direct worker first gets its existing graceful/TERM/KILL
        // ladder. Durable containment then finishes descendants or recovers an
        // orphan after a Machine crash, when the PID map is no longer present.
        if let Err(error) = self
            .args
            .provider_store
            .terminate_account_worker_tree(session_id)
            .await
        {
            tracing::error!(session = session_id, %error, "durable worker containment stop unconfirmed");
            self.cancelled_sessions.lock().insert(session_id.to_owned());
            return false;
        }
        if !self.confirm_account_unit_gone(session_id).await {
            self.cancelled_sessions.lock().insert(session_id.to_owned());
            return false;
        }
        if self.direct_worker_trees.lock().contains(session_id) {
            tracing::error!(
                session = session_id,
                "direct worker subtree exit remains unconfirmed"
            );
            return false;
        }
        if let Err(error) = self
            .args
            .provider_store
            .reconcile_account_worker_boot(session_id)
        {
            tracing::error!(session = session_id, %error, "worker boot evidence unconfirmed");
            return false;
        }
        match self
            .args
            .provider_store
            .account_worker_exit_current(session_id)
        {
            Ok(Some(receipt)) if !receipt.tree_exited => return false,
            Err(error) => {
                tracing::error!(session = session_id, %error, "worker exit journal unconfirmed");
                return false;
            }
            Ok(_) => (), // Legacy workers have no tree proof; their ACK remains leader-only.
        }
        // Only confirmed process termination permits removing its IPC owner.
        // An existing lifecycle fence belongs to the caller, not this helper.
        self.workers.lock().remove(session_id);
        crate::machine_floor::p10_runtime::remove_worker_lease(session_id);
        true
    }

    /// Monotonic ingress sequence for `EnsureSession` frames so an earlier
    /// queued declaration can never clear a later overflowed adopt-only fence.
    pub(super) fn next_ensure_seq(&self) -> u64 {
        self.ensure_ingress_seq.fetch_add(1, Ordering::AcqRel)
    }

    /// Record that an adopt-only replacement declaration at `seq` was rejected
    /// (or refused on core queue overflow). Completely separate from
    /// `reset_fenced_sessions` so unrelated worker-generation rollouts are
    /// never stranded (R2-H5, R2-M5). Also discards any older staged reset
    /// declaration so a rejected declaration can never fall back to an earlier
    /// staged target.
    pub(super) fn fence_rejected_adopt_declaration(&self, session_id: &str, seq: u64) {
        let mut rejected = self.rejected_adopt_declarations.lock();
        let entry = rejected.entry(session_id.to_owned()).or_insert(seq);
        if *entry < seq {
            *entry = seq;
        }
        drop(rejected);
        let mut staged = self.staged_reset_declarations.lock();
        if staged.get(session_id).is_some_and(|prev| prev.seq <= seq) {
            staged.remove(session_id);
        }
    }

    /// Clear a rejected adopt-only declaration fence once a later valid
    /// `EnsureSession` (`seq >= fenced_seq`) is accepted.
    pub(super) fn clear_rejected_adopt_declaration(&self, session_id: &str, seq: Option<u64>) {
        let Some(seq) = seq else {
            return;
        };
        let mut rejected = self.rejected_adopt_declarations.lock();
        if rejected
            .get(session_id)
            .is_some_and(|&fenced| fenced <= seq)
        {
            rejected.remove(session_id);
        }
    }

    /// Synchronously fence an adopt-only replacement declaration that overflowed
    /// the broker core command queue before any subsequent frame is read (R2-H5).
    pub(super) fn fence_overflow_adopt_declaration(
        &self,
        command: &CoreCommand,
        ensure_seq: Option<u64>,
    ) {
        if let CoreCommand::EnsureSession { session } = command
            && session.adopt_only
            && !self.permanently_deleted(&session.session_id)
        {
            self.fence_rejected_adopt_declaration(
                &session.session_id,
                ensure_seq.unwrap_or_else(|| self.next_ensure_seq()),
            );
        }
    }

    pub(super) fn is_adopt_declaration_rejected(&self, session_id: &str) -> bool {
        self.rejected_adopt_declarations
            .lock()
            .contains_key(session_id)
    }

    /// Reject an `EnsureSession` declaration. When `adopt_only` is set (a
    /// replacement declaration paired with a pipelined `StopSession("reset-...")`),
    /// fence any immediately following reset until a valid declaration is
    /// accepted so a rejected declaration can never recycle a healthy worker
    /// onto its previous cached declaration.
    pub(super) fn reject_ensure(
        &self,
        session_id: &str,
        adopt_only: bool,
        ensure_seq: Option<u64>,
        reason: String,
    ) {
        if adopt_only && !self.permanently_deleted(session_id) {
            let seq = ensure_seq.unwrap_or_else(|| self.next_ensure_seq());
            self.fence_rejected_adopt_declaration(session_id, seq);
        }
        self.command_rejected(session_id, format!("ensure:{session_id}"), reason);
    }

    /// Keep a reset's tombstone after its old worker stop stayed unconfirmed,
    /// but let the Controller's next adopt-only declaration (sent ahead of its
    /// next reset) replace the restored one. After an unconfirmed stop no
    /// reset runs until it arrives (`await_declaration`): the stop may stay
    /// unconfirmed past the Controller's own declaration, and relaunching the
    /// superseded one, e.g. an old Provider release, must wait for the next.
    pub(super) fn fence_failed_reset(&self, session_id: &str, await_declaration: bool) {
        self.reset_fenced_sessions
            .lock()
            .insert(session_id.to_owned(), !await_declaration);
    }

    /// Whether a failed reset fences `session_id` and the Controller has not
    /// declared the next reset's session since.
    pub(super) fn reset_awaits_declaration(&self, session_id: &str) -> bool {
        self.reset_fenced_sessions.lock().get(session_id) == Some(&false)
    }

    /// Drop the session's lifecycle tombstone and any failed-reset fence: the
    /// operation that set them has confirmed its stop or been superseded.
    /// Deliberately preserves `rejected_adopt_declarations` so an older
    /// Hibernate or readmission cannot erase a newer overflow/rejection fence
    /// without comparing ingress sequence (R3-M16).
    pub(super) fn release_tombstone(&self, session_id: &str) {
        self.cancelled_sessions.lock().remove(session_id);
        self.reset_fenced_sessions.lock().remove(session_id);
    }

    pub(super) fn permanently_deleted(&self, session_id: &str) -> bool {
        self.permanently_deleted_sessions
            .lock()
            .contains(session_id)
    }

    /// Store `session` as the declaration of a session that a failed reset
    /// still fences, without adopting a worker or launching one. `false` when
    /// it is not adopt-only, would move the session's placement, or the
    /// tombstone belongs to a deletion.
    pub(super) fn redeclare_reset_fenced(
        &self,
        session: &StartSession,
        ensure_seq: Option<u64>,
    ) -> bool {
        let id = &session.session_id;
        if !session.adopt_only || self.mcp_launch_adoption_changed(session) {
            return false;
        }
        {
            // Canonical order: `cancelled_sessions -> permanently_deleted_sessions`.
            let cancelled = self.cancelled_sessions.lock();
            let deleted = self.permanently_deleted_sessions.lock();
            if !cancelled.contains(id)
                || deleted.contains(id)
                || !self.reset_fenced_sessions.lock().contains_key(id)
            {
                return false;
            }
        }
        let mut declared = session.clone();
        declared.adopt_only = false;
        let seq = ensure_seq.unwrap_or_else(|| self.next_ensure_seq());
        {
            let mut sessions = self.sessions.lock();
            mcp_launch::declare(&mut sessions, &mut declared, true);
        }
        {
            let mut staged = self.staged_reset_declarations.lock();
            if staged.get(id).is_none_or(|prev| prev.seq <= seq) {
                staged.insert(
                    id.clone(),
                    StagedResetDeclaration {
                        session: declared.clone(),
                        seq,
                    },
                );
            }
        }
        if let Some(redeclared) = self.reset_fenced_sessions.lock().get_mut(id) {
            *redeclared = true;
        }
        self.clear_rejected_adopt_declaration(id, Some(seq));
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id: id.clone(),
            command_id: format!("ensure:{id}"),
            accepted: true,
            reason: None,
        });
        tracing::info!(
            session = %id,
            provider_version = %declared.provider_version,
            "stored the next reset's declaration while a failed reset fences the session"
        );
        true
    }

    pub(super) async fn admit_ensure_account_binding(
        &self,
        session: &StartSession,
        require_active_lease: bool,
        ensure_seq: Option<u64>,
    ) -> bool {
        if self.account_session_stopped(&session.session_id) {
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                "account session is quiesced".into(),
            );
            return false;
        }
        if let Err(error) = self
            .args
            .provider_store
            .ensure_no_native_purge_active(&session.provider_account_id)
        {
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                error.to_string(),
            );
            return false;
        }
        if let Err(error) = mcp_launch::ensure_donor_ensure_preconditions(self, session).await {
            self.reject_ensure(
                &session.session_id,
                session.adopt_only,
                ensure_seq,
                error.to_string(),
            );
            return false;
        }
        !require_active_lease || lease_active(self)
    }

    pub(super) fn clear_deleted_session_state(&self, session_id: &str) {
        crate::session_workspace::colocated::remove_in_place_marker(
            &self.args.worktree_root,
            session_id,
        );
        self.sessions.lock().remove(session_id);
        self.staged_reset_declarations.lock().remove(session_id);
        self.rejected_adopt_declarations.lock().remove(session_id);
        self.awaiting_reconnect.lock().remove(session_id);
        self.session_states.lock().remove(session_id);
        self.pending_commands.lock().remove(session_id);
        self.clear_terminal_exit_state(session_id);
        self.unpin_fallback(session_id);
    }

    pub(super) fn clear_staged_reset_declaration(&self, session_id: &str, ensure_seq: Option<u64>) {
        let mut staged = self.staged_reset_declarations.lock();
        match ensure_seq {
            Some(seq) => {
                if staged.get(session_id).is_some_and(|prev| prev.seq <= seq) {
                    staged.remove(session_id);
                }
            }
            None => {
                staged.remove(session_id);
            }
        }
    }

    /// Admit an `adopt_only: true` `EnsureSession` declaration inside
    /// `session_lifecycle_gate`. Keeps replacement declarations strictly
    /// separate from live `self.sessions` so neither a rollout `maybe_cutover`
    /// nor a default-account worker snapshot can consume or overwrite the
    /// staged target before the correlated `StopSession("reset-...")` runs
    /// (R3-H6), and emits an explicit correlated `ensure:<sid>` acceptance ACK
    /// so Controller never pipelines a reset into an unfenced older broker
    /// (R3-M17).
    pub(super) async fn admit_adopt_only_ensure(
        self: &Arc<Self>,
        mut session: StartSession,
        ensure_seq: Option<u64>,
    ) {
        let session_id = session.session_id.clone();
        let seq = ensure_seq.unwrap_or_else(|| self.next_ensure_seq());
        let (existing_worker, trigger_cutover) = {
            let mut sessions = self.sessions.lock();
            if let Err(error) = self
                .args
                .provider_store
                .ensure_no_native_purge_active(&session.provider_account_id)
            {
                drop(sessions);
                self.reject_ensure(&session_id, true, Some(seq), error.to_string());
                return;
            }
            let existing_declared = sessions.get(&session_id).cloned();
            super::mcp_launch::preserve_incumbent_extensions(
                &mut session,
                existing_declared.as_ref(),
                true,
            );
            let existing_worker = self
                .workers
                .lock()
                .get(&session_id)
                .map(|worker| worker.snapshot.clone());
            let mut trigger_cutover = false;
            match (&existing_declared, &existing_worker) {
                (None, None) => {
                    sessions.insert(session_id.clone(), session.clone());
                }
                (_, Some(worker))
                    if adopt_completes_live_worker(
                        existing_declared.as_ref(),
                        worker,
                        &session,
                    ) =>
                {
                    sessions.insert(session_id.clone(), session.clone());
                    trigger_cutover = true;
                }
                _ => {}
            }
            let mut staged = self.staged_reset_declarations.lock();
            if staged.get(&session_id).is_none_or(|prev| prev.seq <= seq) {
                staged.insert(
                    session_id.clone(),
                    StagedResetDeclaration {
                        session: session.clone(),
                        seq,
                    },
                );
            }
            (existing_worker, trigger_cutover)
        };
        self.reset_fenced_sessions.lock().remove(&session_id);
        self.clear_rejected_adopt_declaration(&session_id, Some(seq));
        if let Some(worker) = existing_worker {
            self.send_controller(Frame::Snapshot {
                worker: Box::new(worker),
            });
            if trigger_cutover {
                self.maybe_cutover(&session_id);
            }
        } else {
            tracing::debug!(
                session = %session_id,
                "adopted launch registry; waiting for worker reconnect"
            );
            self.arm_reconnect_timeout(session_id.clone());
        }
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id: session_id.clone(),
            command_id: format!("ensure:{session_id}"),
            accepted: true,
            reason: None,
        });
    }

    pub(super) fn current_worker_epoch(&self, session_id: &str) -> Option<String> {
        self.workers
            .lock()
            .get(session_id)
            .map(|worker| worker.epoch.clone())
    }

    /// Record the terminal outcome of a `reset-` stop command ID bound to its
    /// incumbent worker epoch and emit the corresponding `CommandAck` (R3-H7).
    pub(super) fn record_and_ack_reset_outcome(
        &self,
        session_id: &str,
        command_id: String,
        incumbent_epoch: Option<String>,
        accepted: bool,
        took_effect: bool,
        reason: Option<String>,
    ) {
        self.completed_reset_outcomes.lock().record(
            session_id.to_owned(),
            command_id.clone(),
            RecordedResetOutcome {
                incumbent_epoch,
                accepted,
                took_effect,
                reason: reason.clone(),
            },
        );
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id: session_id.to_owned(),
            command_id,
            accepted,
            reason,
        });
    }

    /// Replay a previously recorded `reset-` stop outcome if a reconnect
    /// redelivers the same `command_id` (R3-H7). Never repeats an effected
    /// reset and never fabricates a pre-effect refusal after effect or epoch
    /// drift.
    pub(super) fn replay_recorded_reset_outcome(&self, session_id: &str, command_id: &str) -> bool {
        let Some(recorded) = self
            .completed_reset_outcomes
            .lock()
            .get(session_id, command_id)
            .cloned()
        else {
            return false;
        };
        let reason = if recorded.accepted {
            None
        } else if !recorded.took_effect
            && recorded.reason.as_deref().is_some_and(|r| {
                r.starts_with(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_PREFIX)
            })
        {
            if self.current_worker_epoch(session_id) == recorded.incumbent_epoch {
                recorded.reason
            } else {
                Some(
                    "reset was previously refused before effect; worker epoch changed since"
                        .to_owned(),
                )
            }
        } else {
            recorded.reason
        };
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id: session_id.to_owned(),
            command_id: command_id.to_owned(),
            accepted: recorded.accepted,
            reason,
        });
        true
    }

    /// Peek the session declaration for an incoming `StopSession("reset-...")`
    /// without consuming `staged_reset_declarations` before acquiring the
    /// session lifecycle gate. Replays already-recorded outcomes first so a
    /// retried stop ID never re-executes or falsely certifies no effect
    /// (R3-H6, R3-H7).
    pub(super) fn peek_declared_session_for_reset(
        &self,
        session_id: &str,
        command_id: &str,
    ) -> Option<(StartSession, Option<u64>)> {
        if self.replay_recorded_reset_outcome(session_id, command_id) {
            return None;
        }
        if self
            .resetting_sessions
            .lock()
            .get(session_id)
            .is_some_and(|active| active == command_id)
        {
            return None;
        }
        let incumbent_epoch = self.current_worker_epoch(session_id);
        if self.permanently_deleted(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some("session was deleted; reset was not admitted".to_owned()),
            );
            return None;
        }
        if self.reset_awaits_declaration(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some("reset session metadata was not declared".to_owned()),
            );
            return None;
        }
        if self.is_adopt_declaration_rejected(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON.to_owned()),
            );
            return None;
        }
        if let Some(staged) = self
            .staged_reset_declarations
            .lock()
            .get(session_id)
            .cloned()
        {
            return Some((staged.session, Some(staged.seq)));
        }
        let Some(session) = self.sessions.lock().get(session_id).cloned() else {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some("reset session metadata was not declared".to_owned()),
            );
            return None;
        };
        Some((session, None))
    }

    /// Re-validate and consume the exact staged declaration under
    /// `session_lifecycle_gate` immediately before executing `reset_session`.
    pub(super) fn resolve_reset_session_locked(
        &self,
        session_id: &str,
        command_id: &str,
        peeked_seq: Option<u64>,
        fallback: StartSession,
    ) -> Option<(StartSession, Option<String>)> {
        if self.replay_recorded_reset_outcome(session_id, command_id) {
            return None;
        }
        let incumbent_epoch = self.current_worker_epoch(session_id);
        if self.permanently_deleted(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some("session was deleted; reset was not admitted".to_owned()),
            );
            return None;
        }
        if self.reset_awaits_declaration(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some("reset session metadata was not declared".to_owned()),
            );
            return None;
        }
        if self.is_adopt_declaration_rejected(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON.to_owned()),
            );
            return None;
        }
        let session = {
            let mut staged = self.staged_reset_declarations.lock();
            if let Some(entry) = staged.remove(session_id) {
                entry.session
            } else if peeked_seq.is_some() {
                drop(staged);
                self.record_and_ack_reset_outcome(
                    session_id,
                    command_id.to_owned(),
                    incumbent_epoch,
                    false,
                    false,
                    Some(
                        crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON.to_owned(),
                    ),
                );
                return None;
            } else {
                fallback
            }
        };
        Some((session, incumbent_epoch))
    }

    async fn check_reset_preconditions(
        self: &Arc<Self>,
        session_id: &str,
        command_id: &str,
        incumbent_epoch: Option<String>,
        session: &StartSession,
    ) -> bool {
        if let Err(error) =
            mcp_launch::ensure_donor_reset_preconditions(self, session_id, command_id, session)
                .await
        {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some(error.to_string()),
            );
            return false;
        }
        if !lease_active(self) {
            return false;
        }
        if self.account_session_stopped(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some("account session is quiesced; explicit account admission is required".into()),
            );
            return false;
        }
        if let Err(error) = self
            .args
            .provider_store
            .ensure_no_native_purge_active(&session.provider_account_id)
        {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some(error.to_string()),
            );
            return false;
        }
        if let Err(error) = self.admit_reset_deletion_journal(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some(error.to_string()),
            );
            return false;
        }
        true
    }

    async fn rotate_reset_incarnation(
        self: &Arc<Self>,
        session_id: &str,
        command_id: &str,
        incumbent_epoch: Option<String>,
    ) -> bool {
        // The new lineage is durable before the reset's first effect; if it
        // cannot be confirmed the old lineage stays current and nothing changes.
        if let Err(error) = self.rotate_incarnation(session_id).await {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                incumbent_epoch,
                false,
                false,
                Some(format!(
                    "durable Session incarnation was not confirmed: {error}"
                )),
            );
            return false;
        }
        true
    }

    /// A replay or a known read-only refusal must not revoke the incumbent's
    /// dispatch fence. Repeat these checks after obtaining the lifecycle gate.
    pub(super) fn reset_admission_ready(
        &self,
        session_id: &str,
        command_id: &str,
        use_staged: bool,
    ) -> bool {
        if !lease_active(self) || self.replay_recorded_reset_outcome(session_id, command_id) {
            return false;
        }
        let refusal = if self.permanently_deleted(session_id) {
            Some("session was deleted; reset was not admitted")
        } else if self.account_session_stopped(session_id) {
            Some("account session is quiesced; explicit account admission is required")
        } else if use_staged && self.reset_awaits_declaration(session_id) {
            Some("reset session metadata was not declared")
        } else if use_staged && self.is_adopt_declaration_rejected(session_id) {
            Some(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON)
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                self.current_worker_epoch(session_id),
                false,
                false,
                Some(reason.to_owned()),
            );
            return false;
        }
        true
    }

    /// Check the definitive read-only prerequisites under the ordinary domain
    /// gates, but release those gates before claiming the admission fence.
    /// The actual reset revalidates them after claiming and reacquiring.
    async fn preflight_serialized_reset(
        self: &Arc<Self>,
        session: &StartSession,
        peeked_seq: Option<u64>,
        command_id: &str,
        use_staged: bool,
    ) -> bool {
        let id = &session.session_id;
        let _account = self
            .lock_optional_account_fence(&session.provider_account_id)
            .await;
        let gate = self.session_lifecycle_gate(id);
        let guard = gate.lock().await;
        if !self.validate_reset_admission(session, command_id, use_staged) {
            return false;
        }
        let _guard = match self
            .wait_for_crashed_drain_before_reset(id, &gate, guard)
            .await
        {
            Ok(guard) => guard,
            Err(reason) => {
                self.record_and_ack_reset_outcome(
                    id,
                    command_id.to_owned(),
                    self.current_worker_epoch(id),
                    false,
                    false,
                    Some(reason),
                );
                return false;
            }
        };
        if !self.validate_reset_admission(session, command_id, use_staged) {
            return false;
        }
        let staged = if use_staged {
            self.staged_reset_declarations
                .lock()
                .get(id)
                .map(|entry| entry.session.clone())
        } else {
            None
        };
        if use_staged && peeked_seq.is_some() && staged.is_none() {
            self.record_and_ack_reset_outcome(
                id,
                command_id.to_owned(),
                self.current_worker_epoch(id),
                false,
                false,
                Some(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON.to_owned()),
            );
            return false;
        }
        let mut resolved = staged.unwrap_or_else(|| session.clone());
        resolved.adopt_only = false;
        if resolved.provider != session.provider
            || resolved.provider_account_id != session.provider_account_id
            || resolved.agent_key() != session.agent_key()
        {
            self.command_rejected(
                id,
                command_id.to_owned(),
                "account admission scope changed".into(),
            );
            return false;
        }
        self.check_reset_preconditions(id, command_id, self.current_worker_epoch(id), &resolved)
            .await
    }

    async fn claim_reset_admission(
        self: &Arc<Self>,
        session: &StartSession,
        peeked_seq: Option<u64>,
        command_id: &str,
        use_staged: bool,
    ) -> Option<Option<crate::account_admission::Lease>> {
        let required = match self.worker_admission_required(session) {
            Ok(required) => required,
            Err(error) => {
                self.reject_admission_command(&session.session_id, command_id.to_owned(), &error);
                return None;
            }
        };
        if required
            && !self
                .preflight_serialized_reset(session, peeked_seq, command_id, use_staged)
                .await
        {
            return None;
        }
        self.claim_current_reset_worker(session, command_id, use_staged, required)
            .await
    }

    fn resolve_reset_target_locked(
        &self,
        session_id: &str,
        command_id: &str,
        peeked_staged_seq: Option<u64>,
        session: StartSession,
        use_staged: bool,
    ) -> Option<(StartSession, Option<String>)> {
        if use_staged {
            let (mut resolved, epoch) = self.resolve_reset_session_locked(
                session_id,
                command_id,
                peeked_staged_seq,
                session,
            )?;
            resolved.adopt_only = false;
            return Some((resolved, epoch));
        }
        if self.replay_recorded_reset_outcome(session_id, command_id) {
            return None;
        }
        let epoch = self.current_worker_epoch(session_id);
        if self.permanently_deleted(session_id) {
            self.record_and_ack_reset_outcome(
                session_id,
                command_id.to_owned(),
                epoch,
                false,
                false,
                Some("session was deleted; reset was not admitted".to_owned()),
            );
            return None;
        }
        Some((session, epoch))
    }

    pub(super) async fn reset_session_inner(
        self: &Arc<Self>,
        mut session: StartSession,
        peeked_staged_seq: Option<u64>,
        command_id: String,
        use_staged: bool,
    ) {
        let session_id = session.session_id.clone();
        session.adopt_only = false;
        if !self
            .verify_reset_agent_preflight(&mut session, &command_id)
            .await
        {
            return;
        }
        let Some(admission) = self
            .claim_reset_admission(&session, peeked_staged_seq, &command_id, use_staged)
            .await
        else {
            return;
        };
        let admission_scope = (
            session.provider.clone(),
            session.provider_account_id.clone(),
        );
        let _account_gate = self
            .lock_optional_account_fence(&session.provider_account_id)
            .await;
        let cleanup_gate = self.session_lifecycle_gate(&session_id);
        let _cleanup_guard = match self
            .wait_for_crashed_drain_before_reset(
                &session_id,
                &cleanup_gate,
                cleanup_gate.lock().await,
            )
            .await
        {
            Ok(guard) => guard,
            Err(reason) => {
                let incumbent_epoch = self.current_worker_epoch(&session_id);
                self.record_and_ack_reset_outcome(
                    &session_id,
                    command_id,
                    incumbent_epoch,
                    false,
                    false,
                    Some(reason),
                );
                return;
            }
        };
        if !lease_active(self) || !self.verify_reset_agent(&mut session, &command_id) {
            return;
        }
        if let Some(lease) = &admission
            && let Err(error) = lease.check_worker(
                &session.provider,
                &session.provider_account_id,
                &session.agent_key(),
            )
        {
            self.reject_admission_command(&session_id, command_id, &error);
            return;
        }
        let Some((mut resolved, incumbent_epoch)) = self.resolve_reset_target_locked(
            &session_id,
            &command_id,
            peeked_staged_seq,
            session,
            use_staged,
        ) else {
            return;
        };
        if !self.verify_reset_agent(&mut resolved, &command_id) {
            return;
        }
        if admission_scope
            != (
                resolved.provider.clone(),
                resolved.provider_account_id.clone(),
            )
            && (admission.is_some()
                || !matches!(
                    self.args
                        .provider_store
                        .admissions
                        .policy(&resolved.provider, &resolved.provider_account_id),
                    Ok(crate::account_admission::AdmissionPolicy::Concurrent)
                ))
        {
            self.command_rejected(
                &session_id,
                command_id,
                "account admission scope changed".into(),
            );
            return;
        }
        session = resolved;
        if !self
            .check_reset_preconditions(&session_id, &command_id, incumbent_epoch.clone(), &session)
            .await
        {
            return;
        }
        if !self
            .rotate_reset_incarnation(&session_id, &command_id, incumbent_epoch.clone())
            .await
        {
            return;
        }
        self.revoke_cache_protection(&session, &session_id, "session_reset");
        self.deleted_session_workspaces.lock().remove(&session_id);
        self.resetting_sessions
            .lock()
            .insert(session_id.clone(), command_id.clone());

        self.finish_reset_replacement(
            session,
            session_id,
            command_id,
            incumbent_epoch,
            admission,
            &_cleanup_guard,
        )
        .await;
    }

    async fn finish_reset_replacement(
        self: &Arc<Self>,
        session: StartSession,
        session_id: String,
        command_id: String,
        incumbent_epoch: Option<String>,
        admission: Option<crate::account_admission::Lease>,
        cleanup_guard: &tokio::sync::MutexGuard<'_, ()>,
    ) {
        // Retain narrowly scoped target-cleanup authority for the departing
        // epoch until recycle finishes so terminate/read/uncertainty can settle.
        let mut departing_cleanup = super::wrap_up::capture_departing_cleanup(self, &session_id);
        // Fence both an attached worker and a launch that has not connected yet.
        // The tombstone remains set until every old launch task has observed it.
        self.cancelled_sessions.lock().insert(session_id.clone());
        self.sessions.lock().remove(&session_id);
        self.awaiting_reconnect.lock().remove(&session_id);
        self.session_states.lock().remove(&session_id);
        self.clear_pending_commands_and_retire_unhanded(&session_id);
        self.clear_terminal_exit_state(&session_id);
        self.unpin_fallback(&session_id);
        let predecessor_confirmed = match &admission {
            Some(lease) => lease
                .stop_predecessor(&self.args.provider_store)
                .await
                .is_ok(),
            None => true,
        };
        if !predecessor_confirmed || !self.force_recycle_failed_start(&session_id).await {
            self.resetting_sessions.lock().remove(&session_id);
            self.sessions.lock().insert(session_id.clone(), session);
            self.release_departing_cleanup_and_republish(&mut departing_cleanup);
            self.fence_failed_reset(&session_id, true);
            self.record_and_ack_reset_outcome(
                &session_id,
                command_id,
                incumbent_epoch,
                false,
                true,
                Some("previous worker stop was not confirmed before reset".into()),
            );
            return;
        }

        let deadline = tokio::time::Instant::now() + self.args.worker_ready_timeout;
        while self.launching.lock().contains(&session_id) && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let still_current = self
            .resetting_sessions
            .lock()
            .get(&session_id)
            .is_some_and(|current| current == &command_id);
        if !still_current {
            return;
        }
        if self.launching.lock().contains(&session_id) {
            self.resetting_sessions.lock().remove(&session_id);
            // Keep fencing the stale launch, but restore the declaration so a
            // later reset can still replace it instead of finding no metadata.
            self.sessions.lock().insert(session_id.clone(), session);
            self.release_departing_cleanup_and_republish(&mut departing_cleanup);
            self.fence_failed_reset(&session_id, false);
            self.record_and_ack_reset_outcome(
                &session_id,
                command_id,
                incumbent_epoch,
                false,
                true,
                Some("previous worker launch did not stop before reset".to_owned()),
            );
            return;
        }

        // `force_recycle_failed_start` queues Stop when no worker was attached;
        // do not let that stale command reach the fresh replacement.
        self.clear_crashed_drain(
            &session_id,
            "session reset superseded crashed worker drain",
            false,
        );
        self.clear_pending_commands_and_retire_unhanded(&session_id);
        if !self.insert_reset_session_if_unpurged(
            &session,
            command_id.clone(),
            incumbent_epoch.clone(),
        ) {
            return;
        }
        self.resetting_sessions.lock().remove(&session_id);
        if let Some(lease) = &admission
            && let Err(error) = lease.advance(&self.args.provider_store).await
        {
            self.fence_failed_reset(&session_id, true);
            self.record_and_ack_reset_outcome(
                &session_id,
                command_id,
                incumbent_epoch,
                false,
                true,
                Some(error.to_string()),
            );
            return;
        }
        crate::account_admission::worker_scope(
            admission,
            &self.args.provider_store,
            self.ensure_session_in_lifecycle(session, cleanup_guard, false, None),
        )
        .await;
        self.record_and_ack_reset_outcome(
            &session_id,
            command_id,
            incumbent_epoch,
            true,
            true,
            None,
        );
    }

    pub(super) fn dormant_exit_detail(
        state: WorkerState,
        session_id: &str,
        failures: &HashMap<String, String>,
        terminal_exits: &HashMap<String, String>,
    ) -> Option<String> {
        match state {
            WorkerState::Crashed => failures.get(session_id).cloned(),
            WorkerState::Exited => terminal_exits.get(session_id).cloned(),
            _ => None,
        }
    }

    pub(super) fn clear_terminal_exit_state(&self, session_id: &str) {
        self.startup_failures.lock().remove(session_id);
        self.terminal_exits.lock().remove(session_id);
    }

    pub(super) fn collect_live_worker_snapshots(
        &self,
        sessions: &HashMap<String, StartSession>,
        pending_prompts: &HashMap<String, u64>,
    ) -> Vec<WorkerSnapshot> {
        let workers = self.workers.lock();
        let dispatched = self.dispatched_prompts.lock();
        workers
            .values()
            .map(|worker| {
                let mut snapshot = worker.snapshot.clone();
                let unacked =
                    dispatched.count_unacked_for_epoch(&snapshot.session_id, &worker.epoch);
                snapshot.pending_prompt_count =
                    snapshot.pending_prompt_count.max(unacked).saturating_add(
                        pending_prompts
                            .get(&snapshot.session_id)
                            .copied()
                            .unwrap_or(0),
                    );
                if snapshot.launch.is_none() {
                    snapshot.launch = sessions.get(&snapshot.session_id).cloned();
                }
                snapshot.crashed_drain_active =
                    self.has_crashed_drain_for_epoch(&snapshot.session_id, &worker.epoch);
                snapshot
            })
            .collect()
    }

    pub(super) fn apply_same_epoch_reconnect(
        replaced: Option<&WorkerPeer>,
        epoch: &str,
        current: &mut WorkerPeer,
    ) -> (Option<u32>, Option<WorkerState>) {
        let Some(old) = replaced.filter(|old| old.epoch == epoch) else {
            return (None, None);
        };
        Self::carry_same_epoch_peer_state(old, current);
        let restored_state = (old.validated_terminal_detail.is_some()
            || old.snapshot.state == WorkerState::Exited)
            .then_some(old.snapshot.state);
        (old.peer_pid, restored_state)
    }

    pub(super) fn apply_turn_started_event(
        &self,
        session_id: &str,
        worker: &mut WorkerPeer,
        runtime_seq: u64,
        turn_id: &str,
        command_id: &str,
    ) {
        worker.snapshot.state = WorkerState::Busy;
        worker.snapshot.exit_detail = None;
        worker.validated_terminal_detail = None;
        worker.snapshot.current_turn_id = Some(turn_id.to_owned());
        worker.snapshot.native_cycle_id = None;
        self.dispatched_prompts
            .lock()
            .mark_acked(session_id, command_id);
        Self::note_broker_prompt_event_retired(worker, runtime_seq);
    }

    pub(super) fn reconcile_worker_snapshot_fields(
        worker: &mut WorkerPeer,
        snapshot: &mut WorkerSnapshot,
    ) {
        if snapshot.last_runtime_seq >= worker.pending_prompt_watermark_seq {
            worker.pending_prompt_watermark_seq = snapshot.last_runtime_seq;
        } else {
            snapshot.pending_prompt_count = worker.snapshot.pending_prompt_count;
        }
        if snapshot.last_runtime_seq < worker.snapshot.last_runtime_seq {
            snapshot.background_tasks = worker.snapshot.background_tasks;
            snapshot.worker_pinned_background_tasks =
                worker.snapshot.worker_pinned_background_tasks;
        }
        snapshot.exit_detail = None;
        if let Some((term_seq, term_state, ref detail)) = worker.validated_terminal_detail {
            if snapshot.last_runtime_seq <= term_seq {
                snapshot.state = term_state;
                snapshot.exit_detail = Some(detail.clone());
                snapshot.last_runtime_seq = snapshot.last_runtime_seq.max(term_seq);
            } else if snapshot.state == term_state {
                snapshot.exit_detail = Some(detail.clone());
            } else {
                worker.validated_terminal_detail = None;
            }
        }
    }

    pub(super) fn carry_same_epoch_peer_state(old: &WorkerPeer, new_peer: &mut WorkerPeer) {
        new_peer.pending_prompt_watermark_seq = old.pending_prompt_watermark_seq;
        new_peer.snapshot.pending_prompt_count = old.snapshot.pending_prompt_count;
        new_peer.snapshot.background_tasks = old.snapshot.background_tasks;
        new_peer.snapshot.worker_pinned_background_tasks =
            old.snapshot.worker_pinned_background_tasks;
        new_peer.validated_terminal_detail = old.validated_terminal_detail.clone();
        if old.validated_terminal_detail.is_some() || old.snapshot.state == WorkerState::Exited {
            new_peer.snapshot.state = old.snapshot.state;
            new_peer.snapshot.exit_detail = old.snapshot.exit_detail.clone();
            new_peer.snapshot.last_runtime_seq = old.snapshot.last_runtime_seq;
        }
    }

    pub(super) fn note_broker_prompt_event_retired(worker: &mut WorkerPeer, runtime_seq: u64) {
        if runtime_seq > worker.pending_prompt_watermark_seq {
            worker.pending_prompt_watermark_seq = runtime_seq;
            worker.snapshot.pending_prompt_count =
                worker.snapshot.pending_prompt_count.saturating_sub(1);
        }
    }

    pub(super) fn finalize_unreplaced_disconnect(
        &self,
        session_id: String,
        peer: WorkerPeer,
        exit_detail: Option<String>,
    ) {
        crate::machine_floor::p10_runtime::remove_worker_lease(&session_id);
        let mut snapshot = peer.snapshot;
        let clean_exit = exit_detail.is_none() && snapshot.state == WorkerState::Exited;
        snapshot.current_turn_id = None;
        snapshot.pending_permissions.clear();
        snapshot.pending_prompt_count = 0;
        snapshot.native_cycle_active = false;
        snapshot.native_cycle_id = None;
        if clean_exit {
            snapshot.state = WorkerState::Exited;
            let detail = snapshot.exit_detail.clone().or_else(|| {
                peer.validated_terminal_detail
                    .and_then(|(_, st, text)| (st == WorkerState::Exited).then_some(text))
            });
            snapshot.exit_detail = detail.clone();
            if let Some(detail) = detail {
                self.terminal_exits
                    .lock()
                    .insert(session_id.clone(), detail);
            } else {
                self.terminal_exits.lock().remove(&session_id);
            }
            self.startup_failures.lock().remove(&session_id);
            self.session_states
                .lock()
                .insert(session_id, WorkerState::Exited);
        } else {
            snapshot.state = WorkerState::Crashed;
            snapshot.exit_detail = exit_detail;
            self.terminal_exits.lock().remove(&session_id);
            self.session_states
                .lock()
                .insert(session_id, WorkerState::Crashed);
        }
        self.send_controller(Frame::Snapshot {
            worker: Box::new(snapshot),
        });
    }

    pub(super) fn attach_worker_wrap_up(
        &self,
        session_id: &str,
        connection_id: u64,
        protocol: u16,
        hint_tx: mpsc::Sender<Frame>,
        diag_reply_tx: mpsc::Sender<Frame>,
    ) {
        if let Some(worker) = self.workers.lock().get_mut(session_id)
            && worker.connection_id == connection_id
        {
            worker.negotiated_protocol = protocol;
            worker.hint_tx = Some(hint_tx);
            worker.diag_reply_tx = Some(diag_reply_tx);
        }
    }

    pub(super) fn finish_worker_registration(
        &self,
        session_id: String,
        orphaned_crashed_drains: Vec<(String, String)>,
        restored_state: Option<WorkerState>,
    ) {
        for (sid, cid) in orphaned_crashed_drains {
            self.command_rejected(
                &sid,
                cid,
                "crashed worker replaced before drain completed".into(),
            );
        }
        if !self.cancelled_sessions.lock().contains(&session_id) {
            self.session_states
                .lock()
                .insert(session_id, restored_state.unwrap_or(WorkerState::Starting));
        }
    }
}
