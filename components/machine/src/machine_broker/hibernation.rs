//! Reserve an idle worker and publish its confirmed, resumable exit.

use super::*;

impl Broker {
    /// Release an idle session's worker without deleting the session. Unlike
    /// [`Self::reset_session`] nothing relaunches: the declaration is dropped
    /// and the Controller's next `EnsureSession` resumes the retained native
    /// thread, exactly as after a Machine restart. A turn, a permission prompt
    /// or native background work refuses, because stopping would lose it.
    pub(super) async fn hibernate_session(
        self: &Arc<Self>,
        session_id: String,
        command_id: String,
        expected_worker_epoch: Option<String>,
    ) {
        let cleanup_gate = self.session_lifecycle_gate(&session_id);
        let _cleanup_guard = cleanup_gate.lock().await;
        if self.account_session_stopped(&session_id) || self.permanently_deleted(&session_id) {
            self.command_rejected(
                &session_id,
                command_id,
                "account session is quiesced or deleted; nothing to hibernate".into(),
            );
            return;
        }
        let (mut snapshot, event_sequence) =
            match self.reserve_hibernation(&session_id, expected_worker_epoch.as_deref()) {
                Ok(snapshot) => snapshot,
                Err(reason) => {
                    self.command_rejected(&session_id, command_id, reason.to_owned());
                    return;
                }
            };
        // Retain narrowly scoped target cleanup while the hibernating worker stops.
        let mut departing_cleanup = wrap_up::capture_departing_cleanup(self, &session_id);
        let released = self.sessions.lock().remove(&session_id);
        self.awaiting_reconnect.lock().remove(&session_id);
        self.clear_terminal_exit_state(&session_id);
        self.unpin_fallback(&session_id);
        if !self.stop_reserved_worker(&session_id, true).await {
            if let Some(session) = released {
                self.sessions.lock().insert(session_id.clone(), session);
            }
            self.release_departing_cleanup_and_republish(&mut departing_cleanup);
            // Retain the launch fence and worker ownership for reconciliation.
            self.command_rejected(
                &session_id,
                command_id,
                "worker stop is unconfirmed; retry hibernation after reconciliation".into(),
            );
            return;
        }
        // Only revoke the gateway replay snapshot after the worker stop is confirmed,
        // so a failed hibernation never drops protection for a still-running worker.
        if let Some(session) = &released {
            self.revoke_cache_protection(session, &session_id, "session_hibernated");
        }
        self.clear_pending_commands_and_retire_unhanded(&session_id);
        self.release_tombstone(&session_id);
        self.session_states.lock().remove(&session_id);
        // ACP may publish its terminal status while Stop settles. Even after
        // disconnect the Controller has that newer sequence and would discard
        // the pre-stop snapshot as stale, losing the resumable exit reason.
        snapshot.last_runtime_seq = snapshot
            .last_runtime_seq
            .max(event_sequence.load(Ordering::Relaxed));
        snapshot.state = WorkerState::Exited;
        snapshot.exit_detail = Some("hibernated".to_owned());
        snapshot.background_tasks = Some(0);
        snapshot.worker_pinned_background_tasks = Some(0);
        tracing::info!(session = %session_id, "session hibernated");
        self.send_controller(Frame::Snapshot {
            worker: Box::new(snapshot),
        });
        self.send_controller(Frame::CommandAck {
            busy: None,
            session_id,
            command_id,
            accepted: true,
            reason: None,
        });
    }

    pub(super) fn reserve_hibernation(
        &self,
        session_id: &str,
        expected_worker_epoch: Option<&str>,
    ) -> Result<(WorkerSnapshot, Arc<AtomicU64>), &'static str> {
        // Use the prompt dispatch lock order. Fence further dispatch while the
        // same snapshot that supplied the worker pins is still locked.
        let mut cancelled = self.cancelled_sessions.lock();
        let mut workers = self.workers.lock();
        let peer = workers
            .get_mut(session_id)
            .ok_or("session has no live worker")?;
        let worker = &peer.snapshot;
        if expected_worker_epoch.is_some_and(|epoch| worker.worker_epoch != epoch) {
            return Err("worker epoch changed before hibernation");
        }
        let pending = self.pending_commands.lock();
        let dispatched = self.dispatched_prompts.lock();
        if pending.get(session_id).is_some_and(|queue| {
            queue
                .iter()
                .any(|cmd| matches!(cmd, WorkerCommand::Prompt { .. }))
        }) || dispatched.has_unacked_for_epoch_or_active_ingress(
            session_id,
            &worker.worker_epoch,
            &pending,
        ) {
            return Err("session has queued prompts");
        }
        if let Some(reason) = hibernation_refusal(worker) {
            return Err(reason);
        }
        if self.launching.lock().contains(session_id) {
            return Err("session is starting");
        }
        cancelled.insert(session_id.to_owned());
        let sequence = Arc::new(AtomicU64::new(peer.highest_runtime_seq));
        peer.hibernating = Arc::downgrade(&sequence);
        Ok((worker.clone(), sequence))
    }

    pub(super) fn observe_hibernation_event(
        &self,
        session_id: &str,
        connection_id: u64,
        runtime_seq: u64,
        event: &mut RuntimeEvent,
    ) {
        let Some(sequence) = self
            .workers
            .lock()
            .get(session_id)
            .filter(|peer| peer.connection_id == connection_id)
            .and_then(|peer| peer.hibernating.upgrade())
        else {
            return;
        };
        sequence.fetch_max(runtime_seq, Ordering::Relaxed);
        // A slow cooperative stop may still require the systemd fallback.
        // Preserve sequencing and ACKs without opening a durable failure hold
        // for the expected signal. Only the confirmed snapshot grants revival.
        if let RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some(detail),
        } = event
            && detail == "agent subprocess exited mid-session (signal: 15 (SIGTERM))"
        {
            *event = RuntimeEvent::Status {
                state: WorkerState::Exited,
                detail: None,
            };
        }
    }
}

/// Why a live worker cannot hibernate now, if anything would be lost.
pub(super) fn hibernation_refusal(worker: &WorkerSnapshot) -> Option<&'static str> {
    if worker.state != WorkerState::Running
        || worker.current_turn_id.is_some()
        || worker.native_cycle_active
        || worker.native_cycle_id.is_some()
    {
        Some("session is busy")
    } else if !worker.pending_permissions.is_empty() {
        Some("session is waiting for a permission decision")
    } else if worker.has_worker_pins() {
        Some("session has background work in progress")
    } else if worker.pending_prompt_count > 0 {
        Some("session has a queued prompt")
    } else {
        None
    }
}
