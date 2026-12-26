//! Reserve an idle worker and publish its confirmed, resumable exit.

use super::*;

/// Keep the reservation alive through disconnect. An unconfirmed or cancelled
/// stop must restore the original terminal failure, even if the peer is gone.
pub(super) struct Reservation<'a> {
    broker: &'a Broker,
    session_id: &'a str,
    sequence: Arc<AtomicU64>,
    confirmed: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        // Serialize with handle_worker_event before releasing the prompt fence.
        let _cancelled = self.broker.cancelled_sessions.lock();
        if let Some(peer) = self.broker.workers.lock().get_mut(self.session_id)
            && peer.hibernating.ptr_eq(&Arc::downgrade(&self.sequence))
        {
            peer.hibernating = Default::default();
        }
        let failure = self
            .broker
            .dispatched_prompts
            .lock()
            .hibernation_failures
            .remove(self.session_id);
        if !self.confirmed
            && let Some(mut worker) = failure
        {
            worker.last_runtime_seq = self
                .sequence
                .load(Ordering::Relaxed)
                .max(worker.last_runtime_seq);
            self.broker.send_controller(Frame::Snapshot { worker });
        }
    }
}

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
        let (mut snapshot, mut reservation) =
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
            drop(reservation);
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
        reservation.confirmed = true;
        let last_sequence = reservation.sequence.load(Ordering::Relaxed);
        drop(reservation);
        // Only revoke the gateway replay snapshot after the worker stop is confirmed,
        // so a failed hibernation never drops protection for a still-running worker.
        if let Some(session) = &released {
            self.revoke_cache_protection(session, &session_id, "session_hibernated");
        }
        self.clear_pending_commands_and_retire_unhanded(&session_id);
        self.release_tombstone(&session_id);
        self.session_states.lock().remove(&session_id);
        crate::machine_floor::p10_runtime::remove_worker_lease(&session_id);
        // ACP may publish its terminal status while Stop settles. Even after
        // disconnect the Controller has that newer sequence and would discard
        // the pre-stop snapshot as stale, losing the resumable exit reason.
        snapshot.last_runtime_seq = snapshot.last_runtime_seq.max(last_sequence);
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

    pub(super) fn reserve_hibernation<'a>(
        &'a self,
        session_id: &'a str,
        expected_worker_epoch: Option<&str>,
    ) -> Result<(WorkerSnapshot, Reservation<'a>), &'static str> {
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
        Ok((
            worker.clone(),
            Reservation {
                broker: self,
                session_id,
                sequence,
                confirmed: false,
            },
        ))
    }

    pub(super) fn observe_hibernation_event(
        &self,
        session_id: &str,
        connection_id: u64,
        runtime_seq: u64,
        event: &mut RuntimeEvent,
    ) {
        let workers = self.workers.lock();
        let Some(peer) = workers
            .get(session_id)
            .filter(|peer| peer.connection_id == connection_id)
        else {
            return;
        };
        let Some(sequence) = peer.hibernating.upgrade() else {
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
            && matches!(
                detail.as_str(),
                "agent subprocess exited mid-session (signal: 15 (SIGTERM))"
                    | r#"acp connection: Internal error: "Broken pipe (os error 32)""#
                    | "acp connection: ACP v2 transport closed"
            )
        {
            // The retained worker needs an ACK to exit. Forward a neutral
            // terminal event now and retain the failure until stop is proven.
            let mut failure = Box::new(peer.snapshot.clone());
            failure.state = WorkerState::Crashed;
            failure.exit_detail = Some(detail.clone());
            self.dispatched_prompts
                .lock()
                .hibernation_failures
                .insert(session_id.to_owned(), failure);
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
