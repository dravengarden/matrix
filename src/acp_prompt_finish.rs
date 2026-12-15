//! Post-RPC prompt settlement helpers extracted from `src/acp.rs` to keep
//! `run_session` focused on command routing and turn serialization.

use super::{
    ActivePrompt, AgentSink, Arc, ClientState, Error, Event, Ordering, Result, Status,
    echo_prompt_blocks, finish_prompt_state, mpsc, oneshot, projected_auth_error,
};
use agent_client_protocol::v1::schema::PromptResponse;
use agent_client_protocol::v2::schema::{IdleStateUpdate, StopReason as V2Stop};

pub(super) fn settle_v2_response(
    mut ctx: PromptSettlementContext<'_>,
    response: Result<IdleStateUpdate, Error>,
) {
    use agent_client_protocol::v1::schema::StopReason;
    let idle = match response {
        Ok(idle) => idle,
        Err(error) if error.code == agent_client_protocol::ErrorCode::REQUEST_CANCELLED => {
            return settle_prompt_response(ctx, Ok(PromptResponse::new(StopReason::Cancelled)));
        }
        Err(error) => return settle_prompt_response(ctx, Err(error)),
    };
    let usage = idle
        .usage
        .and_then(|usage| super::v2_protocol::cast(*usage).ok());
    let meta = idle
        .meta
        .and_then(|meta| super::v2_protocol::cast(meta).ok());
    let stop = match idle.stop_reason {
        Some(V2Stop::EndTurn) => StopReason::EndTurn,
        Some(V2Stop::MaxTokens) => StopReason::MaxTokens,
        Some(V2Stop::MaxTurnRequests) => StopReason::MaxTurnRequests,
        Some(V2Stop::Refusal) => StopReason::Refusal,
        Some(V2Stop::Cancelled) => StopReason::Cancelled,
        Some(V2Stop::Error(failure)) => {
            let mut error = failure
                .error
                .map_or_else(Error::internal_error, |error| Error::from(*error));
            if let Some(usage) = usage {
                error.data = Some(serde_json::json!({"usage": usage, "agent": error.data}));
            }
            return settle_prompt_response(ctx, Err(error));
        }
        _ if ctx.cancelled_during_retry => StopReason::Cancelled,
        _ => {
            let observed = PromptResponse::new(StopReason::EndTurn).meta(meta);
            finish_prompt_state(
                ctx.state,
                ctx.prompt,
                ctx.sink,
                ctx.sid,
                &Ok(observed),
                false,
                true,
            );
            let usage = usage.as_ref().and_then(|usage| {
                crate::agent_model::TurnUsage::from_acp_for_provider(ctx.provider, usage)
            });
            if let Some(completion) = ctx.completion.take() {
                let _ = completion.send(Err(
                    "ACP agent did not report why foreground work ended".into()
                ));
            }
            ctx.sink.prompt_completed(ctx.sid, ctx.cmid, "Unknown");
            ctx.sink
                .record_prompt_observation(ctx.sid, "Unknown", usage, None);
            ctx.sink
                .end_turn(ctx.sid, ctx.prompt_turn_id, usage, "Unknown".into());
            ctx.state.set_status(Status::Running, None);
            return;
        }
    };
    settle_prompt_response(ctx, Ok(PromptResponse::new(stop).usage(usage).meta(meta)));
}

pub(super) fn settle_v2_autonomous(state: &ClientState, idle: &IdleStateUpdate) {
    if let Some(usage) = idle
        .meta
        .as_ref()
        .and_then(|meta| state.model_usage.lock().record_turn(Some(meta)))
    {
        state.sink.set_session_usage(&state.session_id, usage);
    }
}

/// Wait until any prior turn's async execution-ledger settlement has emitted
/// `TurnEnded` so the next turn (or clean recycle exit) cannot race ahead (R4-#4).
pub(super) async fn await_prior_turn_settlement(sink: &dyn AgentSink, session_id: &str) {
    if let Some(mut prior_settled) = sink.prior_turn_settlement(session_id) {
        while !*prior_settled.borrow_and_update() {
            if prior_settled.changed().await.is_err() {
                break;
            }
        }
    }
}

/// Drain `seq` plus all subsequent armed prompts that fail `check_turn_admission`
/// in FIFO order and requeue them in reverse order so `Hub::requeue_prompt`
/// preserves exact FIFO ordering (R4-#13).
pub(super) fn salvage_rejected_batch(
    state: &ClientState,
    sink: &dyn AgentSink,
    sid: &str,
    seq: u64,
    reason: &str,
) {
    let rejected = state
        .undispatched_prompts
        .take_rejected_fifo(seq, |ack| sink.check_turn_admission(sid, ack).is_err());
    crate::acp_wrap_up::salvage_fifo_prompts(rejected, reason, |t, c, id, cid| {
        sink.requeue_prompt_with_command_id(sid, t, c, id, cid);
    });
}

/// Settle an armed prompt that was explicitly cancelled before dispatch.
pub(super) fn cancel_unstarted_prompt(
    state: &ClientState,
    sink: &dyn AgentSink,
    sid: &str,
    seq: u64,
    prompt_turn_id: Option<&str>,
) {
    let Some((blocks, cmid, cmd_id, completion)) = state.undispatched_prompts.take(seq) else {
        return;
    };
    let _ = echo_prompt_blocks(state, sid, &blocks, cmid.as_deref());
    sink.retire_unstarted_prompt(sid, cmd_id.as_deref());
    crate::acp_wrap_up::finish_prestart_cancelled(completion, || {
        sink.prompt_completed(sid, cmid.as_deref(), "Cancelled");
        sink.end_turn(sid, prompt_turn_id, None, "Cancelled".to_owned());
        state.set_status(Status::Running, None);
    });
}

/// Settle an armed prompt whose configuration fence or managed round failed.
pub(super) fn fail_unstarted_prompt(
    state: &ClientState,
    sink: &dyn AgentSink,
    sid: &str,
    seq: u64,
    prompt_turn_id: Option<&str>,
    detail: &str,
    cancelled: bool,
) {
    let Some((blocks, cmid, cmd_id, completion)) = state.undispatched_prompts.take(seq) else {
        return;
    };
    let _ = echo_prompt_blocks(state, sid, &blocks, cmid.as_deref());
    sink.retire_unstarted_prompt(sid, cmd_id.as_deref());
    if let Some(tx) = completion {
        let _ = tx.send(Err(detail.to_owned()));
    }
    if !cancelled {
        sink.broadcast_error(Some(sid.to_owned()), format!("prompt blocked: {detail}"));
    }
    let outcome = if cancelled { "Cancelled" } else { "Error" };
    sink.prompt_completed(sid, cmid.as_deref(), outcome);
    // The detail rides the stop reason like every other failed turn, so the
    // transcript says the prompt was never sent instead of offering a
    // transport continuation for a turn that never started.
    let stop = if cancelled {
        outcome.to_owned()
    } else {
        format!("error: prompt blocked: {detail}")
    };
    sink.end_turn(sid, prompt_turn_id, None, stop);
    state.set_status(Status::Running, None);
}

pub(super) struct PromptSettlementContext<'a> {
    pub(super) state: &'a ClientState,
    pub(super) prompt: &'a Arc<ActivePrompt>,
    pub(super) sink: &'a dyn AgentSink,
    pub(super) sid: &'a str,
    pub(super) provider: &'a str,
    pub(super) service_auth_projected: bool,
    pub(super) prompt_turn_id: Option<&'a str>,
    pub(super) cmid: Option<&'a str>,
    pub(super) completion: Option<oneshot::Sender<Result<String, String>>>,
    pub(super) retries: usize,
    pub(super) cancelled_during_retry: bool,
    pub(super) recycled_by_watchdog: bool,
    pub(super) backoff_failure: Option<String>,
    pub(super) usage_refresh: Option<&'a mpsc::UnboundedSender<()>>,
}

pub(super) fn settle_prompt_response(
    mut ctx: PromptSettlementContext<'_>,
    response: Result<PromptResponse, Error>,
) {
    finish_prompt_state(
        ctx.state,
        ctx.prompt,
        ctx.sink,
        ctx.sid,
        &response,
        ctx.recycled_by_watchdog,
        ctx.backoff_failure.is_none(),
    );
    if let Some(reason) = ctx.backoff_failure.take()
        && !ctx.recycled_by_watchdog
    {
        settle_backoff_failure(&mut ctx, &reason);
        return;
    }
    if ctx.cancelled_during_retry
        && !ctx.recycled_by_watchdog
        && !response
            .as_ref()
            .is_err_and(|e| crate::provider::governed_terminal_error(ctx.provider, e))
    {
        settle_cancelled_during_retry(&mut ctx, response);
        return;
    }
    if ctx.recycled_by_watchdog {
        settle_watchdog_recycle(&mut ctx, response);
        return;
    }
    match response {
        Ok(r) => settle_ok_response(&mut ctx, &r),
        Err(e) => settle_error_response(&mut ctx, e),
    }
}

fn settle_backoff_failure(ctx: &mut PromptSettlementContext<'_>, reason: &str) {
    ctx.prompt.pending_empty_stream_update.lock().take();
    if let Some(tx) = ctx.completion.take() {
        ctx.prompt.capture.lock().take();
        let _ = tx.send(Err(reason.to_owned()));
    }
    let err_stop = format!("error: {reason}");
    ctx.sink.prompt_completed(ctx.sid, ctx.cmid, "Error");
    ctx.sink
        .record_prompt_observation(ctx.sid, &err_stop, None, None);
    ctx.sink
        .end_turn(ctx.sid, ctx.prompt_turn_id, None, err_stop);
    ctx.state.set_status(Status::Running, None);
}

fn settle_cancelled_during_retry(
    ctx: &mut PromptSettlementContext<'_>,
    response: Result<PromptResponse, Error>,
) {
    let (obs_usage, obs_meta, failed_recycle_detail) = match response {
        Ok(r) => {
            let usage = r.usage.as_ref().and_then(|u| {
                crate::agent_model::TurnUsage::from_acp_for_provider(ctx.provider, u)
            });
            let stop_reason = format!("{:?}", r.stop_reason);
            let fail = stop_reason
                .eq_ignore_ascii_case("refusal")
                .then(|| "model refusal".to_owned());
            (usage, r.meta, fail)
        }
        Err(e) => {
            let e = projected_auth_error(ctx.provider, ctx.service_auth_projected, false, e);
            let usage =
                crate::acp_wrap_up::turn_usage_from_error_data(ctx.provider, e.data.as_ref());
            let meta = e
                .data
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .cloned();
            let detail = e.to_string();
            (usage, meta, Some(detail))
        }
    };
    let recycle =
        crate::acp_wrap_up::latch_recycle_meta(obs_meta.as_ref(), &ctx.state.recycle_requested);
    if recycle && let Some(detail) = failed_recycle_detail {
        *ctx.state.recycle_error_detail.lock() = Some(detail);
    }
    ctx.sink.prompt_completed(ctx.sid, ctx.cmid, "Cancelled");
    ctx.sink
        .record_prompt_observation(ctx.sid, "Cancelled", obs_usage, obs_meta.as_ref());
    ctx.prompt.pending_empty_stream_update.lock().take();
    if let Some(tx) = ctx.completion.take() {
        let _ = tx.send(Err("prompt cancelled".to_owned()));
    }
    ctx.sink.end_turn(
        ctx.sid,
        ctx.prompt_turn_id,
        obs_usage,
        "Cancelled".to_owned(),
    );
    crate::acp_wrap_up::finish_or_recycle(recycle, &ctx.state.recycle_notify, || {
        ctx.state.set_status(Status::Running, None);
    });
}

fn settle_watchdog_recycle(
    ctx: &mut PromptSettlementContext<'_>,
    response: Result<PromptResponse, Error>,
) {
    let detail = match response {
        Ok(r) => format!("watchdog recycled after {:?}", r.stop_reason),
        Err(e) => {
            projected_auth_error(ctx.provider, ctx.service_auth_projected, false, e).to_string()
        }
    };
    ctx.prompt.pending_empty_stream_update.lock().take();
    if let Some(tx) = ctx.completion.take() {
        ctx.prompt.capture.lock().take();
        let _ = tx.send(Err(detail.clone()));
    }
    let err_stop = format!("error: {detail}");
    ctx.sink.prompt_completed(ctx.sid, ctx.cmid, "Error");
    ctx.sink
        .record_prompt_observation(ctx.sid, &err_stop, None, None);
    ctx.sink
        .end_turn(ctx.sid, ctx.prompt_turn_id, None, err_stop);
    ctx.state.set_status(Status::Crashed, Some(detail));
}

fn settle_ok_response(ctx: &mut PromptSettlementContext<'_>, r: &PromptResponse) {
    let pending_update = ctx.prompt.pending_empty_stream_update.lock().take();
    if ctx.retries == 0
        && let Some(update) = pending_update
    {
        ctx.sink.push(ctx.sid, Event::Update { update });
    }
    if let Some(tx) = ctx.completion.take() {
        let text = ctx.prompt.capture.lock().take().unwrap_or_default();
        let _ = tx.send(Ok(text));
    }
    let stop_reason = format!("{:?}", r.stop_reason);
    let usage = r
        .usage
        .as_ref()
        .and_then(|u| crate::agent_model::TurnUsage::from_acp_for_provider(ctx.provider, u));
    let recycle =
        crate::acp_wrap_up::latch_recycle_meta(r.meta.as_ref(), &ctx.state.recycle_requested);
    if recycle && stop_reason.eq_ignore_ascii_case("refusal") {
        *ctx.state.recycle_error_detail.lock() = Some("model refusal".to_owned());
    }
    ctx.sink.prompt_completed(ctx.sid, ctx.cmid, &stop_reason);
    ctx.sink
        .record_prompt_observation(ctx.sid, &stop_reason, usage, r.meta.as_ref());
    ctx.sink
        .end_turn(ctx.sid, ctx.prompt_turn_id, usage, stop_reason);
    crate::acp_wrap_up::finish_or_recycle(recycle, &ctx.state.recycle_notify, || {
        ctx.state.set_status(Status::Running, None);
    });
    if ctx
        .usage_refresh
        .is_some_and(|refresh| refresh.send(()).is_err())
    {
        tracing::debug!(
            session = %ctx.sid,
            "Grok usage refresh queue closed after prompt"
        );
    }
}

fn settle_error_response(ctx: &mut PromptSettlementContext<'_>, e: Error) {
    let e = projected_auth_error(ctx.provider, ctx.service_auth_projected, false, e);
    let detail = e.to_string();
    let pending_update = ctx.prompt.pending_empty_stream_update.lock().take();
    if let Some(update) = pending_update {
        ctx.sink.push(ctx.sid, Event::Update { update });
    }
    if let Some(tx) = ctx.completion.take() {
        ctx.prompt.capture.lock().take();
        let _ = tx.send(Err(detail.clone()));
    }
    let err_meta = e.data.as_ref().and_then(serde_json::Value::as_object);
    let recycle = crate::acp_wrap_up::meta_requests_worker_recycle(err_meta);
    if recycle {
        *ctx.state.recycle_error_detail.lock() = Some(detail.clone());
        ctx.state.recycle_requested.store(true, Ordering::Release);
    }
    let behavior = crate::provider::behavior(ctx.provider);
    let worker_alive =
        !recycle && crate::provider::keeps_worker_alive_for_behavior(&behavior, &detail);
    if worker_alive {
        tracing::warn!(
            session = %ctx.sid,
            provider = %ctx.provider,
            "provider rejected a recoverable turn; keeping ACP worker alive"
        );
    }
    let err_stop = format!("error: {detail}");
    let err_usage = crate::acp_wrap_up::turn_usage_from_error_data(ctx.provider, e.data.as_ref());
    ctx.sink.prompt_completed(ctx.sid, ctx.cmid, "Error");
    ctx.sink
        .record_prompt_observation(ctx.sid, &err_stop, err_usage, err_meta);
    ctx.sink
        .end_turn(ctx.sid, ctx.prompt_turn_id, err_usage, err_stop);
    ctx.state.set_status(
        if worker_alive {
            Status::Running
        } else {
            Status::Crashed
        },
        Some(detail),
    );
    if recycle {
        ctx.state.recycle_notify.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::{GrokPermissionMode, SessionActivity, model_usage, subagents};
    use crate::agent_model::{SessionUsage, TurnUsage};
    use agent_client_protocol::v1::schema::StopReason;
    use parking_lot::Mutex;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;
    use tokio::sync::watch;

    type RecordedTurnEnd = (Option<String>, Option<TurnUsage>, String);
    type RecordedRequeue = (String, Option<String>, Option<String>);

    #[derive(Default)]
    struct RecordingSink {
        ended_turns: Mutex<Vec<RecordedTurnEnd>>,
        retired_unstarted: Mutex<Vec<String>>,
        requeued: Mutex<Vec<RecordedRequeue>>,
        settlement: Mutex<Option<watch::Receiver<bool>>>,
    }

    impl AgentSink for RecordingSink {
        fn check_turn_admission(
            &self,
            _session_id: &str,
            acknowledged_uncertain_sequence: Option<u64>,
        ) -> Result<(), String> {
            if acknowledged_uncertain_sequence.unwrap_or(0) < 1 {
                Err("uncertain effect requires acknowledgement".to_owned())
            } else {
                Ok(())
            }
        }
        fn prior_turn_settlement(&self, _session_id: &str) -> Option<watch::Receiver<bool>> {
            self.settlement.lock().clone()
        }
        fn retire_unstarted_prompt(&self, _session_id: &str, command_id: Option<&str>) {
            if let Some(cid) = command_id {
                self.retired_unstarted.lock().push(cid.to_owned());
            }
        }
        fn end_turn(
            &self,
            _session_id: &str,
            turn_id: Option<&str>,
            usage: Option<TurnUsage>,
            stop_reason: String,
        ) {
            self.ended_turns
                .lock()
                .push((turn_id.map(str::to_owned), usage, stop_reason));
        }
        fn set_status(&self, _session_id: &str, _status: Status, _detail: Option<String>) {}
        fn push(&self, _session_id: &str, _event: Event) {}
        fn push_tagged(&self, _session_id: &str, _event: Event, _cmid: Option<String>) {}
        fn set_config_options(&self, _session_id: &str, _options: serde_json::Value) {}
        fn set_agent_session_id(&self, _session_id: &str, _agent_session_id: String) {}
        fn set_session_usage(&self, _session_id: &str, _usage: SessionUsage) {}
        fn schedule_wakeup(&self, _session_id: &str, _delay_seconds: i64, _prompt: String) {}
        fn session_is_system(&self, _session_id: &str) -> bool {
            false
        }
        fn broadcast_error(&self, _session_id: Option<String>, _message: String) {}
        fn requeue_prompt(
            &self,
            _session_id: &str,
            text: String,
            _content: Vec<serde_json::Value>,
            cmid: Option<String>,
        ) {
            self.requeued.lock().push((text, cmid, None));
        }
        fn requeue_prompt_with_command_id(
            &self,
            _session_id: &str,
            text: String,
            _content: Vec<serde_json::Value>,
            cmid: Option<String>,
            command_id: Option<String>,
        ) {
            self.requeued.lock().push((text, cmid, command_id));
        }
    }

    fn test_state(sink: Arc<RecordingSink>) -> ClientState {
        let (prompt_cancellation, _) = watch::channel(0_u64);
        ClientState {
            btw: Mutex::default(),
            memory: None,
            sink,
            session_id: "sess-test".to_owned(),
            provider_id: "antigravity".to_owned(),
            service_auth_projected: false,
            pending: Mutex::new(HashMap::new()),
            elicitations: Mutex::new(HashSet::new()),
            url_elicitations: Mutex::new(HashMap::new()),
            pending_tools: Mutex::new(HashMap::new()),
            prompt_lock: tokio::sync::Mutex::new(()),
            active_prompt: Mutex::new(None),
            last_prompt_terminal_reply: AtomicBool::new(false),
            recycle_requested: Arc::new(AtomicBool::new(false)),
            recycle_error_detail: Arc::new(Mutex::new(None)),
            undispatched_prompts: Arc::new(crate::acp_wrap_up::UndispatchedPrompts::default()),
            recycle_notify: tokio::sync::Notify::new(),
            steering_gate: tokio::sync::Mutex::new(()),
            activity: Mutex::new(SessionActivity::default()),
            native_cycle: Mutex::new(None),
            prompt_cancellation,
            codex_full_access: AtomicBool::new(false),
            grok_permission_mode: Arc::new(Mutex::new(GrokPermissionMode::AlwaysApprove)),
            suppress_updates: AtomicBool::new(false),
            last_echoed_user_contents: Mutex::new(Vec::new()),
            last_progress: Mutex::new(Instant::now()),
            open_tools: Mutex::new(HashSet::new()),
            recycler: super::super::process::Recycler::Uncontained,
            backoff: Mutex::new(None),
            model_label: Mutex::new(None),
            subagents: Mutex::new(subagents::Subagents::default()),
            model_usage: Mutex::new(model_usage::ModelUsage::default()),
        }
    }

    #[test]
    fn cancelled_during_retry_latches_recycle_error_on_err_and_refusal_only() {
        // 1. Err with recycle_worker: true + turn_usage -> latches recycle_error_detail AND preserves usage.
        let sink = Arc::new(RecordingSink::default());
        let state = test_state(Arc::clone(&sink));
        let prompt = Arc::new(ActivePrompt::new(false, Some("turn-1".into()), false));
        let err = Error::new(-32603, "provider auth failed").data(serde_json::json!({
            "cowboy": {
                "recycle_worker": true,
                "turn_usage": { "inputTokens": 40, "outputTokens": 10, "totalTokens": 50 }
            }
        }));
        settle_prompt_response(
            PromptSettlementContext {
                state: &state,
                prompt: &prompt,
                sink: sink.as_ref(),
                sid: "sess-test",
                provider: "antigravity",
                service_auth_projected: false,
                prompt_turn_id: Some("turn-1"),
                cmid: None,
                completion: None,
                retries: 0,
                cancelled_during_retry: true,
                recycled_by_watchdog: false,
                backoff_failure: None,
                usage_refresh: None,
            },
            Err(err),
        );
        assert!(state.recycle_requested.load(Ordering::Acquire));
        assert!(
            state
                .recycle_error_detail
                .lock()
                .as_deref()
                .is_some_and(|d| d.contains("provider auth failed")),
            "Stop+error recycle must latch recycle_error_detail so worker exits Crashed"
        );
        let ended = sink.ended_turns.lock();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].1.map(|u| u.total_tokens), Some(50));

        // 2. Ok(Refusal) with recycle_worker: true -> latches "model refusal".
        let sink2 = Arc::new(RecordingSink::default());
        let state2 = test_state(Arc::clone(&sink2));
        let prompt2 = Arc::new(ActivePrompt::new(false, Some("turn-2".into()), false));
        let refusal_meta: serde_json::Map<String, serde_json::Value> =
            serde_json::from_value(serde_json::json!({ "cowboy": { "recycle_worker": true } }))
                .unwrap();
        let refusal = PromptResponse::new(StopReason::Refusal).meta(refusal_meta);
        settle_prompt_response(
            PromptSettlementContext {
                state: &state2,
                prompt: &prompt2,
                sink: sink2.as_ref(),
                sid: "sess-test",
                provider: "antigravity",
                service_auth_projected: false,
                prompt_turn_id: Some("turn-2"),
                cmid: None,
                completion: None,
                retries: 0,
                cancelled_during_retry: true,
                recycled_by_watchdog: false,
                backoff_failure: None,
                usage_refresh: None,
            },
            Ok(refusal),
        );
        assert!(state2.recycle_requested.load(Ordering::Acquire));
        assert_eq!(
            state2.recycle_error_detail.lock().as_deref(),
            Some("model refusal")
        );

        // 3. Ok(Cancelled) with recycle_worker: true -> clean recycle (no recycle_error_detail).
        let sink3 = Arc::new(RecordingSink::default());
        let state3 = test_state(Arc::clone(&sink3));
        let prompt3 = Arc::new(ActivePrompt::new(false, Some("turn-3".into()), false));
        let clean_meta: serde_json::Map<String, serde_json::Value> =
            serde_json::from_value(serde_json::json!({ "cowboy": { "recycle_worker": true } }))
                .unwrap();
        let cancelled = PromptResponse::new(StopReason::Cancelled).meta(clean_meta);
        settle_prompt_response(
            PromptSettlementContext {
                state: &state3,
                prompt: &prompt3,
                sink: sink3.as_ref(),
                sid: "sess-test",
                provider: "antigravity",
                service_auth_projected: false,
                prompt_turn_id: Some("turn-3"),
                cmid: None,
                completion: None,
                retries: 0,
                cancelled_during_retry: true,
                recycled_by_watchdog: false,
                backoff_failure: None,
                usage_refresh: None,
            },
            Ok(cancelled),
        );
        assert!(state3.recycle_requested.load(Ordering::Acquire));
        assert!(state3.recycle_error_detail.lock().is_none());
    }

    #[tokio::test]
    async fn await_prior_turn_settlement_waits_until_settled_flag_flips() {
        let sink = Arc::new(RecordingSink::default());
        let (tx, rx) = watch::channel(false);
        *sink.settlement.lock() = Some(rx);
        let sink_clone = Arc::clone(&sink);
        let handle = tokio::spawn(async move {
            await_prior_turn_settlement(sink_clone.as_ref(), "sess-test").await;
        });
        tokio::task::yield_now().await;
        assert!(!handle.is_finished());
        tx.send(true).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("settlement wait finishes")
            .unwrap();
    }
}
