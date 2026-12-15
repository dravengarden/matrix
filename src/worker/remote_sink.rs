//! ACP `AgentSink` adapter emitting worker `RuntimeEvent`s.

use super::*;

#[derive(Clone)]
pub struct RemoteSink {
    pub shared: Arc<Shared>,
}

impl RemoteSink {
    fn delivery_open(&self) -> bool {
        // A requested rollout drain is not a Stop. Fence late ACP delivery
        // once actual teardown has begun, even if a turn id is still cached.
        !self
            .shared
            .crashed_drain
            .terminal_stop
            .load(Ordering::Acquire)
            && !self.shared.crashed_drain.draining.load(Ordering::Acquire)
    }

    fn status_state(status: Status) -> WorkerState {
        match status {
            Status::Starting => WorkerState::Starting,
            Status::Running => WorkerState::Running,
            Status::Busy => WorkerState::Busy,
            Status::Exited | Status::Interrupted => WorkerState::Exited,
            Status::Crashed => WorkerState::Crashed,
        }
    }

    fn emit_event(&self, event: Event, cmid: Option<String>) {
        let runtime = match event {
            Event::Update { mut update } => {
                if update["sessionUpdate"] == "user_message_chunk"
                    && let Some(cid) = cmid.as_deref()
                {
                    let _ = self.shared.take_prompt_command(Some(cid));
                }
                if update["sessionUpdate"] == "compaction_update"
                    && update["status"] == "completed"
                    && let Some(observer) = &self.shared.request_observer
                {
                    observer.compacted(crate::logs::now_ms());
                }
                let mut stored = self.shared.echo_artifacts.lock();
                crate::artifacts::reference_echoed_image(&mut update, stored.make_contiguous());
                drop(stored);
                RuntimeEvent::Update { update, cmid }
            }
            Event::PermissionRequest {
                request_id,
                tool_call,
                options,
            } => RuntimeEvent::PermissionRequest {
                request_id,
                tool_call,
                options,
            },
            Event::PermissionResolved {
                request_id,
                option_id,
            } => RuntimeEvent::PermissionResolved {
                request_id,
                option_id,
            },
            Event::Lifecycle { status, detail } => {
                self.emit_or_defer_status(Self::status_state(status), detail);
                return;
            }
            Event::TurnEnd { stop_reason, usage } => {
                self.emit_turn_ended(None, usage, stop_reason);
                return;
            }
        };
        self.shared.emit(runtime);
    }

    fn emit_or_defer_status(&self, mut state: WorkerState, detail: Option<String>) {
        if state == WorkerState::Running && self.shared.snapshot.lock().drain_requested {
            state = WorkerState::Draining;
        }
        if matches!(
            state,
            WorkerState::Running | WorkerState::Draining | WorkerState::Crashed
        ) {
            let mut pending = self.shared.pending_turn_settlement.lock();
            if let Some(slot) = pending.as_mut()
                && !*slot.done_rx.borrow()
            {
                // Defer the turn's terminal status until execution-ledger
                // settlement publishes `TurnEnded` so Controller's active-turn
                // guard never drops `Running` or a recoverable failure detail (R5-H3).
                slot.deferred_status = Some((state, detail));
                return;
            }
        }
        self.shared.emit(RuntimeEvent::Status { state, detail });
    }

    fn emit_turn_ended(
        &self,
        explicit_turn_id: Option<&str>,
        usage: Option<crate::agent_model::TurnUsage>,
        stop_reason: String,
    ) {
        let turn_id = explicit_turn_id
            .map(str::to_owned)
            .or_else(|| self.shared.snapshot.lock().current_turn_id.clone())
            .unwrap_or_else(|| "unknown-turn".to_owned());
        let ended = RuntimeEvent::TurnEnded {
            usage,
            turn_id: turn_id.clone(),
            stop_reason,
        };
        // A sandboxed turn completes only once the target proved every
        // process it started gone (design R3-5, R3-6).
        if let Some(execution) = &self.shared.execution
            && let Some(settled) = execution.finish_turn(&turn_id)
        {
            self.spawn_deferred_turn_ended(ended, settled, |fut| execution.spawn_settled(fut));
            return;
        }
        self.shared.emit(ended);
    }

    pub(super) fn spawn_deferred_turn_ended<F, S>(&self, ended: RuntimeEvent, settled: F, spawn: S)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
        S: FnOnce(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>),
    {
        let shared = Arc::clone(&self.shared);
        let publisher_guard = shared.crashed_drain.enter_event_publisher(&shared);
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        let settlement_id = shared.settlement_seq.fetch_add(1, Ordering::Relaxed) + 1;
        *shared.pending_turn_settlement.lock() = Some(super::PendingTurnSettlement {
            id: settlement_id,
            done_rx,
            deferred_status: None,
        });
        spawn(Box::pin(async move {
            let _guard = publisher_guard;
            settled.await;
            shared.emit(ended);
            let deferred = {
                let mut pending = shared.pending_turn_settlement.lock();
                if pending.as_ref().is_some_and(|s| s.id == settlement_id) {
                    pending.take().and_then(|s| s.deferred_status)
                } else {
                    None
                }
            };
            if let Some((mut state, detail)) = deferred {
                if state == WorkerState::Running && shared.snapshot.lock().drain_requested {
                    state = WorkerState::Draining;
                }
                shared.emit(RuntimeEvent::Status { state, detail });
            }
            let _ = done_tx.send(true);
        }));
    }
}

impl super::Shared {
    pub(super) fn record_prompt_command(&self, cmid: Option<String>, command_id: String) {
        const RETAINED: usize = 64;
        let mut prompts = self.prompt_commands.lock();
        prompts.push_back((cmid, command_id));
        while prompts.len() > RETAINED {
            prompts.pop_front();
        }
    }

    pub(super) fn take_prompt_command(&self, cmid: Option<&str>) -> Option<String> {
        let mut prompts = self.prompt_commands.lock();
        let pos = prompts
            .iter()
            .position(|(stored_cmid, _)| stored_cmid.as_deref() == cmid)?;
        prompts.remove(pos).map(|(_, command_id)| command_id)
    }

    pub(super) fn remove_prompt_command_id(&self, command_id: &str) {
        let mut prompts = self.prompt_commands.lock();
        if let Some(pos) = prompts
            .iter()
            .rposition(|(_, stored_id)| stored_id == command_id)
        {
            prompts.remove(pos);
        }
    }

    pub(super) fn note_accepted_unstarted_prompt(&self, command_id: &str) {
        let mut snapshot = self.snapshot.lock();
        let mut pending = self.accepted_unstarted_prompts.lock();
        pending.insert(command_id.to_owned());
        snapshot.pending_prompt_count = u64::try_from(pending.len()).unwrap_or(u64::MAX);
    }

    pub(super) fn retire_accepted_unstarted_prompt(&self, command_id: &str) {
        let changed = {
            let mut snapshot = self.snapshot.lock();
            self.retire_accepted_unstarted_locked(&mut snapshot, command_id)
        };
        if changed {
            self.pending_snapshot_dirty.store(true, Ordering::Release);
            let _ = self.notify.send(());
        }
    }

    pub(super) fn retire_accepted_unstarted_locked(
        &self,
        snapshot: &mut crate::runtime_wire::WorkerSnapshot,
        command_id: &str,
    ) -> bool {
        let mut pending = self.accepted_unstarted_prompts.lock();
        if pending.remove(command_id) {
            snapshot.pending_prompt_count = u64::try_from(pending.len()).unwrap_or(u64::MAX);
            true
        } else {
            false
        }
    }
}

/// Process one broker `WorkerCommand`, flushing outbox events and publishing an
/// updated snapshot before ACKing an accepted `Prompt` (R4-#3). Returns `true`
/// when a renewed crashed-worker drain completed immediately after ACK.
pub(super) async fn process_broker_command(
    shared: &Arc<super::Shared>,
    cmd_tx: &mut Option<tokio::sync::mpsc::UnboundedSender<crate::acp::AgentCommand>>,
    command: crate::runtime_wire::WorkerCommand,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    last_sent: &mut u64,
) -> anyhow::Result<bool> {
    let is_prompt = matches!(command, crate::runtime_wire::WorkerCommand::Prompt { .. });
    let ack = super::handle_command(shared, cmd_tx, command);
    super::send_outbox(shared, writer, last_sent).await?;
    if is_prompt
        && matches!(
            ack,
            crate::runtime_wire::Frame::CommandAck { accepted: true, .. }
        )
    {
        super::write_frame(
            writer,
            &crate::runtime_wire::Frame::Snapshot {
                worker: Box::new(shared.snapshot()),
            },
        )
        .await?;
    }
    super::write_frame(writer, &ack).await?;
    super::crashed_drain::finish_if_drained(shared, writer).await
}

impl AgentSink for RemoteSink {
    fn btw_capabilities(&self, _session: &str, caps: Option<crate::runtime_wire::BtwCapabilities>) {
        self.shared.snapshot.lock().btw = caps;
        self.shared
            .pending_snapshot_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        let _ = self.shared.notify.send(());
    }
    fn btw_event(
        &self,
        session: &str,
        request: &str,
        conversation: &str,
        event: crate::runtime_wire::BtwEventPayload,
    ) {
        let _ = self.shared.btw.send(crate::runtime_wire::Frame::BtwEvent {
            session_id: session.into(),
            worker_epoch: self.shared.worker_epoch.clone(),
            request_id: request.into(),
            conversation_id: conversation.into(),
            event,
        });
    }
    fn check_turn_admission(
        &self,
        session_id: &str,
        acknowledged_uncertain_sequence: Option<u64>,
    ) -> Result<(), String> {
        if session_id != self.shared.session_id {
            return Ok(());
        }
        execution_launch::check_prompt_admission(
            &self.shared,
            None,
            acknowledged_uncertain_sequence,
        )
    }

    fn prior_turn_settlement(
        &self,
        session_id: &str,
    ) -> Option<tokio::sync::watch::Receiver<bool>> {
        if session_id != self.shared.session_id {
            return None;
        }
        self.shared
            .pending_turn_settlement
            .lock()
            .as_ref()
            .map(|slot| slot.done_rx.clone())
    }

    fn retire_unstarted_prompt(&self, session_id: &str, command_id: Option<&str>) {
        if session_id != self.shared.session_id {
            return;
        }
        if let Some(command_id) = command_id {
            self.shared.retire_accepted_unstarted_prompt(command_id);
        }
    }

    fn begin_turn(
        &self,
        session_id: &str,
        turn_id: &str,
        command_id: &str,
        acknowledged_uncertain_sequence: Option<u64>,
    ) -> Result<(), String> {
        if session_id != self.shared.session_id {
            return Ok(());
        }
        execution_launch::begin_prompt_turn(
            &self.shared,
            turn_id,
            acknowledged_uncertain_sequence,
        )?;
        self.shared.emit(RuntimeEvent::TurnStarted {
            turn_id: turn_id.to_owned(),
            command_id: command_id.to_owned(),
        });
        Ok(())
    }

    fn end_turn(
        &self,
        session_id: &str,
        turn_id: Option<&str>,
        usage: Option<crate::agent_model::TurnUsage>,
        stop_reason: String,
    ) {
        if session_id != self.shared.session_id {
            return;
        }
        self.emit_turn_ended(turn_id, usage, stop_reason);
    }
    fn delivery_target_is_current(
        &self,
        session_id: &str,
        target: &crate::send_delivery::DeliveryTarget,
    ) -> bool {
        let snapshot = self.shared.snapshot.lock();
        session_id == self.shared.session_id
            && snapshot.worker_epoch == target.worker_epoch
            && snapshot.delivery_turn_id() == Some(target.turn_id.as_str())
            && self.delivery_open()
    }
    fn wrap_up_hint_slot(
        &self,
        session_id: &str,
    ) -> Option<Arc<crate::acp_wrap_up::WrapUpHintSlot>> {
        (session_id == self.shared.session_id).then(|| Arc::clone(&self.shared.wrap_up_hint))
    }
    fn raw_wrap_up_launch_eligible(&self, session_id: &str) -> bool {
        session_id == self.shared.session_id && self.shared.raw_wrap_up_launch_eligible()
    }
    fn raw_native_steering_launch_eligible(&self, session_id: &str) -> bool {
        session_id == self.shared.session_id && self.shared.raw_native_steering_launch_eligible()
    }
    fn wrap_up_target_matches(
        &self,
        session_id: &str,
        target: &crate::send_delivery::DeliveryTarget,
    ) -> bool {
        let snapshot = self.shared.snapshot.lock();
        session_id == self.shared.session_id
            && snapshot.wrap_up_steering
            && snapshot.worker_epoch == target.worker_epoch
            && snapshot.current_turn_id.as_deref() == Some(target.turn_id.as_str())
            && self.delivery_open()
            && !super::snapshot_is_managed_read_only(&snapshot)
    }
    fn set_active_turn_nonce(&self, session_id: &str, turn: Option<(String, String)>) {
        if session_id == self.shared.session_id
            && let Some(execution) = &self.shared.execution
        {
            execution.set_active_turn_nonce(turn);
        }
    }
    fn record_proxy_uncertain_effect(&self, session_id: &str, method: &str) {
        if session_id != self.shared.session_id {
            return;
        }
        if let Some(ledger) = self
            .shared
            .execution
            .as_ref()
            .and_then(|execution| execution.ledger())
        {
            ledger.mark_uncertain(method);
        } else {
            let prev = self
                .shared
                .snapshot
                .lock()
                .uncertain_effect
                .as_ref()
                .map_or(0, |effect| effect.sequence);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
                });
            self.shared
                .mark_uncertain_effect(method, prev.saturating_add(1).max(now));
        }
    }
    fn record_unconfirmed_exit_if_sandboxed(&self, session_id: &str) {
        if session_id != self.shared.session_id {
            return;
        }
        if let Some(ledger) = self
            .shared
            .execution
            .as_ref()
            .and_then(|execution| execution.ledger())
        {
            ledger.mark_uncertain("process/start");
        }
    }
    fn session_is_managed_read_only(&self, session_id: &str) -> bool {
        session_id == self.shared.session_id && self.shared.managed_read_only()
    }
    fn managed_config_option_allowed(&self, session_id: &str, config_id: &str) -> bool {
        session_id == self.shared.session_id && self.shared.preset_options.contains(config_id)
    }
    fn managed_prompt_meta(
        &self,
        session_id: &str,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
        if !self.session_is_managed_read_only(session_id) {
            return Ok(None);
        }
        if let Some(remote) = &self.shared.managed_round {
            return remote
                .marker
                .lock()
                .as_ref()
                .map(|round| Some(round.prompt_meta()))
                .ok_or_else(|| "managed call round is unavailable".to_owned());
        }
        crate::managed_calls::round::read_round(&self.shared.workspace_path)
            .map(|round| Some(round.prompt_meta()))
            .ok_or_else(|| "managed call round is unavailable".to_owned())
    }
    fn managed_round_fence(
        &self,
        session_id: &str,
    ) -> Option<tokio::sync::watch::Receiver<Option<Result<(), String>>>> {
        (session_id == self.shared.session_id)
            .then(|| {
                self.shared
                    .managed_round
                    .as_ref()
                    .map(|round| round.ready.clone())
            })
            .flatten()
    }
    fn prompt_started(&self, _session_id: &str, cmid: Option<&str>) {
        if let Some(observer) = &self.shared.request_observer {
            observer.prompt_started(crate::logs::now_ms());
        }
        self.shared.telemetry.lock().started(cmid);
    }

    fn prompt_completed(&self, _session_id: &str, cmid: Option<&str>, outcome: &str) {
        if let Some(cmid) = cmid {
            crate::logs::wait_cache::record_notice_receipt(&self.shared.session_id, cmid, outcome);
        }
        self.shared.telemetry.lock().completed(cmid, outcome);
    }

    fn record_prompt_observation(
        &self,
        session_id: &str,
        stop_reason: &str,
        usage: Option<crate::agent_model::TurnUsage>,
        meta: Option<&serde_json::Map<String, serde_json::Value>>,
    ) {
        if let Some(observer) = &self.shared.request_observer {
            observer.record_prompt_observation(stop_reason, usage, meta);
        }
        let Some(meta) = meta.filter(|_| session_id == self.shared.session_id) else {
            return;
        };
        // The ACP settlement calls this before end_turn for success and
        // failure. Release the snapshot before emit acquires the outbox.
        let provider = self
            .shared
            .snapshot
            .lock()
            .launch
            .as_ref()
            .map(|launch| launch.provider.clone());
        if let Some(provider) = provider
            && let Some(update) = request_observation::Observer::passive_update(&provider, meta)
        {
            self.shared
                .emit(RuntimeEvent::Update { update, cmid: None });
        }
    }

    fn set_status(&self, _session_id: &str, status: Status, detail: Option<String>) {
        self.emit_or_defer_status(Self::status_state(status), detail);
    }

    fn push(&self, _session_id: &str, event: Event) {
        self.emit_event(event, None);
    }

    fn push_tagged(&self, _session_id: &str, event: Event, cmid: Option<String>) {
        self.emit_event(event, cmid);
    }

    fn set_config_options(&self, _session_id: &str, mut options: serde_json::Value) {
        if self.shared.managed_read_only() {
            if let Some(options) = options.as_array_mut() {
                options.retain(|option| {
                    option["id"]
                        .as_str()
                        .is_some_and(|id| self.shared.preset_options.contains(id))
                });
            } else {
                options = serde_json::json!([]);
            }
        }
        if let Some(observer) = &self.shared.request_observer {
            observer.observe_config_options(&options);
        }
        self.shared.emit(RuntimeEvent::ConfigOptions { options });
    }

    fn set_agent_session_id(&self, _session_id: &str, agent_session_id: String) {
        if let Some(observer) = &self.shared.request_observer {
            observer.native_id(&agent_session_id);
        }
        self.shared.emit(RuntimeEvent::AgentSessionId {
            agent_session_id,
            materialized: false,
        });
    }

    fn set_forked_agent_session_id(&self, _session_id: &str, agent_session_id: String) {
        if let Some(observer) = &self.shared.request_observer {
            observer.native_id(&agent_session_id);
        }
        self.shared.emit(RuntimeEvent::AgentSessionId {
            agent_session_id,
            materialized: true,
        });
    }

    /// Never waits: a busy or full outbox drops the update and counts it for
    /// that child, whose next emitted update reports the gap.
    fn observe_subagent(
        &self,
        _session_id: &str,
        child_session_id: &str,
        update: serde_json::Value,
    ) {
        let shared = &self.shared;
        if !shared.observation.enabled.load(Ordering::Relaxed) {
            return;
        }
        let update = crate::runtime_wire::bound_observed_update(update, OBSERVE_MAX_BYTES);
        let mut dropped = shared.observation.dropped.lock();
        let outbox = shared
            .outbox
            .try_lock()
            .filter(|outbox| outbox.len() < OBSERVE_OUTBOX_LIMIT);
        let Some(mut outbox) = outbox else {
            if dropped.len() < OBSERVE_DROP_CHILDREN || dropped.contains_key(child_session_id) {
                *dropped.entry(child_session_id.to_owned()).or_default() += 1;
            }
            return;
        };
        let mut observed = serde_json::json!({
            "sessionUpdate": crate::runtime_wire::SUBAGENT_EVENT_UPDATE,
            "childSessionId": child_session_id,
            "update": update,
        });
        if let Some(count) = dropped.remove(child_session_id) {
            observed["dropped"] = count.into();
        }
        drop(dropped);
        shared.emit_locked(
            &mut outbox,
            RuntimeEvent::Update {
                update: observed,
                cmid: None,
            },
        );
    }

    fn set_session_usage(&self, _session_id: &str, usage: crate::agent_model::SessionUsage) {
        let configured_size = self
            .shared
            .snapshot
            .lock()
            .launch
            .as_ref()
            .and_then(|launch| launch.context_window);
        self.shared.emit(RuntimeEvent::ContextUsage {
            used: usage.used,
            size: configured_size.map_or(usage.size, |size| size.min(usage.size)),
            raw: usage.raw,
            observed_at_ms: usage.observed_at_ms,
        });
    }

    fn set_worker_background_pins(&self, _session_id: &str, legacy: u32, pins: Option<u32>) {
        let update = crate::agent_sink::worker_background_pins_update(legacy, pins);
        self.shared
            .emit(RuntimeEvent::Update { update, cmid: None });
    }

    fn report_worker_tasks(
        &self,
        _session_id: &str,
        report: crate::runtime_wire::worker_task::Report,
    ) {
        self.shared.emit(RuntimeEvent::Update {
            update: serde_json::json!({
                "sessionUpdate": crate::runtime_wire::worker_task::WORKER_TASK_REPORT_UPDATE,
                "report": report,
            }),
            cmid: None,
        });
    }

    fn set_native_cycle(&self, _session_id: &str, cycle_id: Option<&str>) {
        self.shared.emit(RuntimeEvent::Update {
            update: crate::runtime_wire::native_cycle_update(cycle_id),
            cmid: None,
        });
    }

    fn set_account_unit(
        &self,
        _session_id: &str,
        unit: Option<crate::runtime_wire::AccountUnitHandle>,
    ) {
        self.shared.snapshot.lock().account_unit = unit;
        let _ = self.shared.notify.send(());
    }

    fn schedule_wakeup(&self, _session_id: &str, delay_seconds: i64, prompt: String) {
        self.shared.emit(RuntimeEvent::ScheduleWakeup {
            delay_seconds,
            prompt,
        });
    }

    fn session_is_system(&self, _session_id: &str) -> bool {
        self.shared.system
    }

    fn broadcast_error(&self, _session_id: Option<String>, message: String) {
        self.shared.emit(RuntimeEvent::Error { message });
    }

    fn requeue_prompt(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
    ) {
        self.requeue_prompt_with_command_id(session_id, text, content, cmid, None);
    }

    fn requeue_prompt_with_command_id(
        &self,
        _session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        explicit_command_id: Option<String>,
    ) {
        let content = if content.is_empty() && !text.is_empty() {
            vec![serde_json::json!({"type": "text", "text": text})]
        } else {
            content
        };
        let command_id = if let Some(cid) = explicit_command_id {
            self.shared.remove_prompt_command_id(&cid);
            cid
        } else {
            self.shared
                .take_prompt_command(cmid.as_deref())
                .unwrap_or_else(|| "unknown-command".to_owned())
        };
        self.shared.emit(RuntimeEvent::UndeliveredPrompt {
            command_id,
            cmid,
            content,
            error: "agent failed before accepting prompt".to_owned(),
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
impl RemoteSink {
    #[must_use]
    pub fn for_provider_test(provider: &str) -> Self {
        let (shared, _notify) = super::shared();
        let launch = serde_json::json!({
            "session_id": shared.session_id,
            "provider": provider,
            "cwd": "/tmp",
            "generation": shared.generation,
        });
        shared.snapshot.lock().launch =
            Some(serde_json::from_value(launch).expect("test worker launch"));
        Self { shared }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::send_delivery::DeliveryTarget;

    #[test]
    fn rollout_drain_current_turn_sink_rechecks_live_targets() {
        let (shared, _notify) = super::super::shared();
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        let target = DeliveryTarget {
            worker_epoch: shared.worker_epoch.clone(),
            turn_id: "turn-1".into(),
        };
        {
            let mut snapshot = shared.snapshot.lock();
            snapshot.drain_requested = true;
            snapshot.wrap_up_steering = true;
            snapshot.state = WorkerState::Busy;
            snapshot.current_turn_id = Some(target.turn_id.clone());
        }
        assert!(sink.delivery_target_is_current("sess-1", &target));
        assert!(sink.wrap_up_target_matches("sess-1", &target));
        assert!(!sink.delivery_target_is_current("other-session", &target));
        assert!(!sink.wrap_up_target_matches("other-session", &target));
        for stale in [
            DeliveryTarget {
                worker_epoch: "old-epoch".into(),
                ..target.clone()
            },
            DeliveryTarget {
                turn_id: "old-turn".into(),
                ..target.clone()
            },
        ] {
            assert!(!sink.delivery_target_is_current("sess-1", &stale));
            assert!(!sink.wrap_up_target_matches("sess-1", &stale));
        }
        shared.snapshot.lock().wrap_up_steering = false;
        assert!(!sink.wrap_up_target_matches("sess-1", &target));
        shared.snapshot.lock().wrap_up_steering = true;

        // Idle draining and a later native cycle can no longer address the
        // old turn, and a self-started cycle is a Steer-only target.
        {
            let mut snapshot = shared.snapshot.lock();
            snapshot.state = WorkerState::Draining;
            snapshot.current_turn_id = None;
        }
        assert!(!sink.delivery_target_is_current("sess-1", &target));
        assert!(!sink.wrap_up_target_matches("sess-1", &target));
        let native = DeliveryTarget {
            turn_id: "native-cycle".into(),
            ..target.clone()
        };
        sink.set_native_cycle("sess-1", Some(&native.turn_id));
        assert!(sink.delivery_target_is_current("sess-1", &native));
        assert!(!sink.wrap_up_target_matches("sess-1", &native));

        // Actual teardown fences late ACP work even if the snapshot still
        // contains an active turn's identity.
        shared.emit(RuntimeEvent::TurnStarted {
            turn_id: target.turn_id.clone(),
            command_id: "prompt".into(),
        });
        assert!(sink.delivery_target_is_current("sess-1", &target));
        shared.crashed_drain.draining.store(true, Ordering::Release);
        assert!(!sink.delivery_target_is_current("sess-1", &target));
        assert!(!sink.wrap_up_target_matches("sess-1", &target));
        shared.crashed_drain.mark_terminal_stop();
        assert!(!sink.delivery_target_is_current("sess-1", &target));
        assert!(!sink.wrap_up_target_matches("sess-1", &target));
    }
}
