//! Queued prompt dispatcher and dispatch fencing.

use super::super::*;
use crate::core::wait_reason;
use crate::core::{ActorPromptEnd, Of};

/// Drain the Hub→dispatcher channel: each [`DispatchReq`] is a queued prompt the
/// Hub decided is ready to send. We forward it to the session's agent. On
/// success, derive the auto-title from the first prompt (a no-op after the
/// first); on failure, clear the in-flight guard (so the queue can keep
/// draining) and surface the error to every client.
pub async fn run_dispatcher(
    state: Arc<AppState>,
    rx: mpsc::Receiver<DispatchReq>,
    shutdown: watch::Receiver<bool>,
) {
    // Shared with the prompts of session actors.
    let places = state.hub.dispatch_places();
    let send = |req, place| dispatch_in_queue(Arc::clone(&state), req, place);
    dispatch_in_places(rx, shutdown, places, send).await;
    tracing::info!("dispatcher shutting down (channel closed)");
}

/// Send a prompt of the Hub in the queue of its account, if that has one. One that
/// has to wait goes back at once: here it would take the place of other accounts.
async fn dispatch_in_queue(
    state: Arc<AppState>,
    req: DispatchReq,
    place: tokio::sync::OwnedSemaphorePermit,
) {
    let cmid = req.cmid.as_deref().unwrap_or_default();
    let leaves = state.hub.leave_from_hub(&req.session_id, cmid);
    if leaves.is_none() && req.ownership.supervision().is_some() {
        drop(place);
        wait_supervised(state, req).await;
        return;
    }
    let Some(_leaves) = leaves else {
        let reason = format!(
            "{}{}",
            session_maintenance::WAIT_PREFIX,
            wait_reason::TURNS_FULL
        );
        retain_failed_dispatch(
            &state.hub,
            req.session_id,
            req.text,
            req.content,
            req.cmid,
            req.origin,
            req.initiator,
            &reason,
            req.explicit,
        );
        return;
    };
    dispatch_one(state, req).await;
    drop(place);
}

/// Between two looks whether a supervised prompt may leave.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(1);

/// A prompt of the superagent is in no queue to which it could go back. It waits here,
/// without a place, and is still the one its session sends. When that ends, as when the
/// owner writes there, stops or pauses it, or when the Controller stops, it is given up:
/// it did not leave.
async fn wait_supervised(state: Arc<AppState>, req: DispatchReq) {
    let (session, cmid) = (req.session_id.as_str(), req.cmid.as_deref());
    let (Some(cmid), Some(context)) = (cmid, req.ownership.supervision()) else {
        return;
    };
    let hub = &state.hub;
    hub.begin_supervised_wait(session, cmid);
    let goes =
        || hub.supervised_waits(session, cmid) && hub.superagent_dispatch_current(context, cmid);
    let turn = async {
        while goes() {
            tokio::time::sleep(LOOK_AGAIN).await;
            if !hub.prompt_may_leave(session, cmid) {
                continue;
            }
            let place = hub.dispatch_places().acquire_owned();
            tokio::pin!(place);
            let place = loop {
                tokio::select! {
                    biased;
                    // Never closed.
                    place = &mut place => break place.ok()?,
                    () = tokio::time::sleep(LOOK_AGAIN) => {
                        if !goes() {
                            return None;
                        }
                        // It stays the first of its account.
                        let _ = hub.prompt_may_leave(session, cmid);
                    }
                }
            };
            if goes()
                && let Some(leaves) = hub.leave_from_hub(session, cmid)
            {
                return Some((leaves, place));
            }
        }
        None
    };
    let mut shutdown = state.shutdown.clone();
    let turn = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => None,
        turn = turn => turn,
    };
    let unstopped = hub.end_supervised_wait(session, cmid);
    if let Some(_turn) = turn.filter(|_| unstopped) {
        dispatch_one(Arc::clone(&state), req).await;
    } else {
        tracing::info!(session, cmid, "a supervised prompt was given up unsent");
        hub.abandon_superagent_prompt(session, cmid);
    }
}

/// Start `send` for each request in order while there is a place, and finish
/// what was started and what is left when `shutdown` comes.
async fn dispatch_in_places<T, F>(
    mut rx: mpsc::Receiver<T>,
    mut shutdown: watch::Receiver<bool>,
    places: Arc<tokio::sync::Semaphore>,
    send: impl Fn(T, tokio::sync::OwnedSemaphorePermit) -> F,
) where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let mut dispatches = tokio::task::JoinSet::new();
    loop {
        let req = tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { rx.close(); }
                rx.recv().await
            }
            result = dispatches.join_next(), if !dispatches.is_empty() => {
                if let Some(Err(error)) = result { tracing::error!(%error, "dispatch task failed"); }
                continue;
            }
            req = rx.recv(), if places.available_permits() > 0 => req,
            // Only to look again. A place is taken with a prompt in hand.
            _ = places.acquire(), if places.available_permits() == 0 => continue,
        };
        let Some(req) = req else { break };
        // At once, unless a session actor just took the last one. The place
        // comes back when the task ends, panics or is dropped.
        let place = Arc::clone(&places).acquire_owned().await;
        let place = place.expect("the places are never closed");
        dispatches.spawn(send(req, place));
    }
    while let Some(result) = dispatches.join_next().await {
        if let Err(error) = result {
            tracing::error!(%error, "dispatch task failed while draining");
        }
    }
}

pub async fn dispatch_preflight<T>(
    shutdown: &mut watch::Receiver<bool>,
    preparation: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = shutdown.wait_for(|stopping| *stopping) => {
            Err("Controller disconnected for shutdown; prompt remains queued".into())
        }
        result = preparation => result,
    }
}

pub async fn dispatch_one(state: Arc<AppState>, req: DispatchReq) {
    if super::super::colocated_preparation::pending(&state.hub, &req.session_id).is_some() {
        state.hub.requeue_dispatch(
            &req.session_id,
            req.text,
            req.content,
            req.cmid,
            req.origin,
            req.initiator,
            req.explicit,
        );
        return;
    }
    if state
        .hub
        .session_info(&req.session_id)
        .is_some_and(|info| info.meta.require_colocated_admission().is_err())
    {
        retain_failed_dispatch(
            &state.hub,
            req.session_id,
            req.text,
            req.content,
            req.cmid,
            req.origin,
            req.initiator,
            crate::core::SessionMeta::COLOCATED_ADMISSION_UNAVAILABLE,
            req.explicit,
        );
        return;
    }
    let refusal = match agents::policy::admit_dispatch(&state, &req.session_id).await {
        agents::policy::Admission::Ready => None,
        agents::policy::Admission::Wait(reason) => {
            Some(format!("{}{reason}", session_maintenance::WAIT_PREFIX))
        }
        agents::policy::Admission::Refused(reason) => Some(reason),
    };
    if let Some(refusal) = refusal {
        retain_failed_dispatch(
            &state.hub,
            req.session_id,
            req.text,
            req.content,
            req.cmid,
            req.origin,
            req.initiator,
            &refusal,
            req.explicit,
        );
        return;
    }
    if req.ownership.supervision().is_some() {
        superagent::dispatch(state, req).await;
        return;
    }
    // Named-only accounts: admission, account state and uncertain effects,
    // before anything can revive a worker.
    let gate = provider_accounts::controls::before_dispatch(&state.accounts, &req.session_id);
    match gate.await {
        Ok(()) => dispatch_admitted(state, req).await,
        Err(reason) => {
            // The dispatch ownership is held until the prompt is requeued.
            let DispatchReq {
                session_id,
                text,
                content,
                cmid,
                origin,
                initiator,
                explicit,
                ownership: _ownership,
                ..
            } = req;
            // A paused send refused by a limit the gate just refreshed keeps
            // its intent, like any later transient refusal.
            retain_failed_dispatch(
                &state.hub, session_id, text, content, cmid, origin, initiator, &reason, explicit,
            );
        }
    }
}

enum PreflightOutcome {
    Ready(Option<Box<crate::supervisor::RecoveryHandoff>>),
    Retain(String),
    WorkspaceWait(String),
}

async fn prepare_dispatch_preflight(
    state: &Arc<AppState>,
    req: &DispatchReq,
    content: &[serde_json::Value],
) -> PreflightOutcome {
    let session_id = req.session_id.as_str();
    let cmid = req.cmid.as_deref();
    let mut shutdown = state.shutdown.clone();
    let recovery = match dispatch_preflight(
        &mut shutdown,
        execution::recovery::before_dispatch(state, session_id),
    )
    .await
    {
        Ok(recovery) => recovery,
        Err(error) => return PreflightOutcome::Retain(error),
    };
    // A failed or interrupted Web workspace preparation left this session on
    // its source checkout; prepare it again before any worker can start.
    // Maintenance leaves a held send alone until the workspace is ready.
    if let Some(wait) = workspace_preparation::resume(state, session_id) {
        return PreflightOutcome::WorkspaceWait(wait);
    }
    // A directory MCP default must be part of the first launch.
    if let Err(error) = dispatch_preflight(&mut shutdown, async {
        mcp_bindings::defaults::apply(state, session_id).await;
        mcp_bindings::defaults::verify_required(state, session_id).await
    })
    .await
    {
        return PreflightOutcome::Retain(error);
    }
    let is_command_or_compaction = crate::session_context::is_command_blocks(content)
        || crate::wrap_up::is_compaction_prompt_blocks(content);
    session_context::rollover::before_dispatch(
        state,
        session_id,
        &req.text,
        content,
        cmid,
        req.origin.as_ref(),
        &req.trigger,
        &req.dispatch_origin,
    )
    .await;
    // Links wait for a real message: a preamble would break a slash command or compaction.
    if !is_command_or_compaction
        && let Err(error) = session_context::claim_carrier(state, session_id, cmid).await
    {
        return PreflightOutcome::Retain(error);
    }
    PreflightOutcome::Ready(recovery.map(Box::new))
}

async fn dispatch_admitted(state: Arc<AppState>, req: DispatchReq) {
    let hub = &state.hub;
    // A user send retries a preparation that failed permanently; the
    // preflight below then holds the prompt until the target is ready.
    if req.explicit {
        execution::sessions::retry_blocked(&state, &req.session_id);
    }
    let Some(blocks) = build_prompt_blocks(&req.text, &req.content) else {
        tracing::warn!(session = %req.session_id, "queued prompt had no content; dropping");
        hub.clear_in_flight(&req.session_id);
        return;
    };
    let canonical_content: Vec<serde_json::Value> = blocks
        .iter()
        .map(|block| serde_json::to_value(block).expect("ACP content serializes"))
        .collect();
    let preflight = prepare_dispatch_preflight(&state, &req, &canonical_content).await;
    let DispatchReq {
        ownership,
        session_id,
        text,
        content,
        cmid,
        explicit,
        origin,
        initiator,
        dispatch_origin,
        trigger,
    } = req;
    let retain =
        |sid: String, text, content, cmid: Option<String>, origin, initiator, error: &str| {
            retain_failed_dispatch(
                hub, sid, text, content, cmid, origin, initiator, error, explicit,
            );
        };
    let recovery = match preflight {
        PreflightOutcome::Ready(recovery) => recovery.map(|r| *r),
        PreflightOutcome::Retain(error) => {
            retain(session_id, text, content, cmid, origin, initiator, &error);
            return;
        }
        PreflightOutcome::WorkspaceWait(wait) => {
            // An explicit send keeps its intent through Pause; maintenance
            // retries it once the workspace is prepared, not meanwhile.
            retain_failed_dispatch(
                hub, session_id, text, content, cmid, origin, initiator, &wait, explicit,
            );
            return;
        }
    };
    let plugin_key = provider_fence_key_for_session(hub, &session_id);
    if let Some(other) = notice_preflight_gate(
        &state,
        plugin_key.as_ref(),
        &session_id,
        cmid.as_deref(),
        recovery.is_none(),
    ) {
        finish_deferred_dispatch(
            hub, other, session_id, text, content, cmid, origin, initiator, explicit,
        );
        return;
    }
    let notice_rt = notice_runtime_before_send(&state, &session_id, cmid.as_deref());
    let claim_token =
        match managed_calls::before_notice_dispatch(&state, &session_id, cmid.as_deref()).await {
            managed_calls::DispatchGate::Proceed(token) => token,
            managed_calls::DispatchGate::DropDuplicate => {
                hub.drop_dispatch(&ownership);
                return;
            }
            managed_calls::DispatchGate::Requeue(reason) => {
                retain(session_id, text, content, cmid, origin, initiator, &reason);
                return;
            }
        };
    let (dispatch_cmid, legacy_order) = match prepare_dispatch_delivery(
        &state,
        &session_id,
        cmid,
        dispatch_origin,
        trigger,
    )
    .await
    {
        Ok(delivery) => delivery,
        Err((retired_cmid, "prompt operation id was durably retired")) => {
            managed_calls::after_notice_dispatch_error(
                &state,
                &session_id,
                Some(retired_cmid.as_str()),
                claim_token.as_ref(),
            )
            .await;
            hub.confirm_durably_retired_cmid(&session_id, &retired_cmid);
            hub.clear_in_flight(&session_id);
            return;
        }
        Err((failed_cmid, reason)) => {
            managed_calls::after_notice_dispatch_error(
                &state,
                &session_id,
                Some(failed_cmid.as_str()),
                claim_token.as_ref(),
            )
            .await;
            retain(
                session_id,
                text,
                content,
                Some(failed_cmid),
                origin,
                initiator,
                reason,
            );
            return;
        }
    };
    let cmid = Some(dispatch_cmid.clone());
    let explicit_command_id = claim_token.as_ref().map(|token| token.command_id.clone());
    let outcome = dispatch_with_p10_guard(
        &state,
        plugin_key.as_ref(),
        &session_id,
        &text,
        &content,
        blocks,
        &dispatch_cmid,
        recovery,
        explicit_command_id,
        legacy_order,
    )
    .await;
    finish_dispatch_outcome(
        &state,
        outcome,
        ownership,
        session_id,
        text,
        content,
        cmid,
        origin,
        initiator,
        explicit,
        claim_token,
        notice_rt,
    )
    .await;
}

fn is_proven_non_delivery_send_error(error: &str) -> bool {
    error.starts_with(super::super::session_maintenance::WAIT_PREFIX)
        || error == crate::provider_behavior::NATIVE_RESTORE_TIMEOUT_HOLD
        || error.contains("agent advance is pending")
        || error.contains("finishing hibernation")
        || error.contains("is not connected")
        || error.contains("disconnected before prompt handoff")
        || error.contains("is not permitted")
        || error.contains("P10 admission frozen")
        || error.contains("lacks fresh authenticated egress")
        || error.contains("Execution recovery failed")
        || error.contains("execution environment was lost")
        || error.contains("session workspace")
        || error.contains("unknown session")
        || error.contains("trashed")
        || error.contains("colocated")
        || error.contains("unhanded:")
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_with_p10_guard(
    state: &Arc<AppState>,
    plugin_key: Option<&(String, String)>,
    session_id: &str,
    text: &str,
    content: &[serde_json::Value],
    blocks: Vec<ContentBlock>,
    dispatch_cmid: &str,
    recovery: Option<crate::supervisor::RecoveryHandoff>,
    explicit_command_id: Option<String>,
    legacy_order: Option<crate::store::session_widgets::order::ClearOrder>,
) -> SyncSendOutcome {
    let pre_gate = check_sync_dispatch_gates(
        state,
        plugin_key,
        session_id,
        Some(dispatch_cmid),
        recovery.is_none(),
    );
    if !matches!(pre_gate, SyncSendOutcome::Ready) {
        drop(legacy_order);
        return pre_gate;
    }

    let cmid_str = dispatch_cmid.to_owned();
    let attempt_effect = format!("{dispatch_cmid}:attempt:{}", uuid::Uuid::new_v4().simple());
    let p10_dispatch_guard = if let Some(info) = state.hub.session_info(session_id) {
        // Cancel any prior 202 queued Prepared hold (`effect_id == dispatch_cmid`)
        // so live policy/auth/egress updates between enqueue and dispatch never
        // trigger conflicting-replay errors, while still blocking retries if any
        // prior attempt ended Unknown or Dispatched (#4, #6).
        if let Some(store) = state.store.as_ref() {
            let owner = info.meta.owner_user_id.as_deref().unwrap_or("local");
            if let Err(err) = crate::supervisor::p10::cancel_queued_prepared_session_hold(
                store,
                owner,
                dispatch_cmid,
                &format!("superseded-by:{attempt_effect}"),
                chrono::Utc::now().timestamp_millis(),
            )
            .await
            {
                let (_, reason) = super::super::session_create_replay::p10_gate_error(err);
                tracing::warn!(session_id, %reason, "P10 dispatch blocked by prior uncertain attempt");
                drop(legacy_order);
                return SyncSendOutcome::SendError(reason);
            }
        }
        match super::super::session_create_replay::p10_prepare_session_effect(
            state,
            &info.meta,
            crate::supervisor::p10::P10_CAP_DELIVER,
            dispatch_cmid,
            &attempt_effect,
        )
        .await
        {
            Ok(guard) => guard,
            Err((_, reason)) => {
                tracing::warn!(session_id, %reason, "P10 dispatch preparation refused");
                drop(legacy_order);
                return SyncSendOutcome::SendError(reason);
            }
        }
    } else {
        None
    };

    if let Some(guard) = p10_dispatch_guard.as_ref() {
        match super::super::session_create_replay::p10_mark_dispatched_session_effect(
            state,
            Some(guard),
        )
        .await
        {
            Ok(Some(crate::supervisor::p10::P10DispatchTransition::DispatchedNow) | None) => {}
            Ok(Some(crate::supervisor::p10::P10DispatchTransition::AlreadyFinal)) => {
                drop(legacy_order);
                return SyncSendOutcome::Sent {
                    title: first_prompt_title(text, content),
                };
            }
            Ok(Some(crate::supervisor::p10::P10DispatchTransition::AlreadyNonDispatch)) => {
                drop(legacy_order);
                return SyncSendOutcome::SendError(
                    "P10 dispatch reservation already non-dispatch; fresh admission required"
                        .into(),
                );
            }
            Ok(Some(crate::supervisor::p10::P10DispatchTransition::AlreadyDispatched)) => {
                drop(legacy_order);
                return SyncSendOutcome::SendError(
                    "P10 prior dispatch outcome uncertain; refusing duplicate send".into(),
                );
            }
            Err((_, reason)) => {
                super::super::session_create_replay::p10_cancel_prepared(
                    state,
                    Some(guard),
                    &format!("mark-dispatched-refused:{attempt_effect}"),
                )
                .await;
                tracing::warn!(session_id, %reason, "P10 dispatch MarkDispatched refused");
                drop(legacy_order);
                return SyncSendOutcome::SendError(reason);
            }
        }
    }

    let outcome = send_under_dispatch_fence(
        state,
        plugin_key,
        session_id,
        text,
        content,
        blocks,
        Some(&cmid_str),
        recovery,
        explicit_command_id,
    );
    drop(legacy_order);
    if let Some(guard) = p10_dispatch_guard.as_ref() {
        settle_dispatch_p10_outcome(state, guard, &attempt_effect, &outcome).await;
    }
    outcome
}

async fn settle_dispatch_p10_outcome(
    state: &Arc<AppState>,
    guard: &crate::supervisor::p10::P10EffectGuard,
    attempt_effect: &str,
    outcome: &SyncSendOutcome,
) {
    match outcome {
        SyncSendOutcome::Sent { .. } => {
            super::super::session_create_replay::p10_settle_status(
                state,
                Some(guard),
                attempt_effect,
                StatusCode::OK,
                true,
            )
            .await;
        }
        SyncSendOutcome::RequeueByFence => {
            super::super::session_create_replay::p10_settle_proven_non_delivery(
                state,
                Some(guard),
                &format!("proven-non-delivery:requeue-by-fence:{attempt_effect}"),
                true,
            )
            .await;
        }
        SyncSendOutcome::WakeForAgent(_) => {
            super::super::session_create_replay::p10_settle_proven_non_delivery(
                state,
                Some(guard),
                &format!("proven-non-delivery:wake-for-agent:{attempt_effect}"),
                true,
            )
            .await;
        }
        SyncSendOutcome::HandoffRefusal(_) => {
            super::super::session_create_replay::p10_settle_proven_non_delivery(
                state,
                Some(guard),
                &format!("proven-non-delivery:handoff-refusal:{attempt_effect}"),
                true,
            )
            .await;
        }
        SyncSendOutcome::SendError(err) if is_proven_non_delivery_send_error(err) => {
            super::super::session_create_replay::p10_settle_proven_non_delivery(
                state,
                Some(guard),
                &format!("proven-non-delivery:send-refused:{attempt_effect}"),
                true,
            )
            .await;
        }
        SyncSendOutcome::Ready | SyncSendOutcome::SendError(_) => {
            super::super::session_create_replay::p10_settle_status(
                state,
                Some(guard),
                attempt_effect,
                StatusCode::INTERNAL_SERVER_ERROR,
                true,
            )
            .await;
        }
    }
}

/// Fix dispatch provenance as before. Reconcile only pre-existing legacy
/// claims, retaining their Clear order through handoff; no new prompt delta.
async fn prepare_dispatch_delivery(
    state: &AppState,
    session_id: &str,
    cmid: Option<String>,
    dispatch_origin: crate::prompt_origin::DeliveryOrigin,
    trigger: crate::prompt_origin::DeliveryOrigin,
) -> Result<
    (
        String,
        Option<crate::store::session_widgets::order::ClearOrder>,
    ),
    (String, &'static str),
> {
    let (cmid, _) =
        record_dispatch_provenance(state, session_id, cmid, dispatch_origin, trigger).await?;
    let order = sol_delegation::delivery::reconcile(state, session_id)
        .await
        .map_err(|reason| {
            state.hub.disarm_pending_echo(session_id, &cmid);
            (cmid.clone(), reason)
        })?;
    Ok((cmid, order))
}

/// Persist Controller dispatch provenance before handoff. If a client-supplied
/// `cmid` collides with an earlier dispatch carrying a different `(origin,
/// trigger)`, mint a fresh dispatch cmid so a caller can never inherit an
/// earlier owner dispatch's provenance.
pub async fn record_dispatch_provenance(
    state: &AppState,
    session_id: &str,
    preferred_cmid: Option<String>,
    dispatch_origin: crate::prompt_origin::DeliveryOrigin,
    trigger: crate::prompt_origin::DeliveryOrigin,
) -> Result<(String, i64), (String, &'static str)> {
    record_dispatch_provenance_in(
        &state.hub,
        state.store.as_ref(),
        session_id,
        preferred_cmid,
        dispatch_origin,
        trigger,
    )
    .await
}

pub(crate) async fn record_dispatch_provenance_in(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    preferred_cmid: Option<String>,
    dispatch_origin: crate::prompt_origin::DeliveryOrigin,
    trigger: crate::prompt_origin::DeliveryOrigin,
) -> Result<(String, i64), (String, &'static str)> {
    let is_reserved_cmid = |id: &str| {
        crate::agent_model::is_reserved_call_notice_cmid(id)
            || id.starts_with(crate::core::MANAGED_CALL_CMID_PREFIX)
            || id.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
            || id.starts_with("cowboy-superagent:")
    };
    let fresh_cmid = || format!("cowboy-dispatch:{}", uuid::Uuid::new_v4().simple());
    let mut dispatch_cmid = preferred_cmid.unwrap_or_else(fresh_cmid);
    let renamed = |old: String| {
        let new = hub.rename_dispatch(session_id, &old, fresh_cmid());
        new.map_err(|reason| (old, reason))
    };
    if hub
        .prompt_dispatch_record(session_id, &dispatch_cmid)
        .is_some_and(|existing| existing.origin != dispatch_origin)
    {
        if is_reserved_cmid(&dispatch_cmid) {
            return Err((
                dispatch_cmid,
                "conflicting provenance for reserved message id",
            ));
        }
        dispatch_cmid = renamed(dispatch_cmid)?;
    }
    let dispatched_at_ms = chrono::Utc::now().timestamp_millis();
    if let Some(store) = store {
        let mut record = crate::prompt_origin::PromptDispatchRecord {
            session_id: session_id.to_owned(),
            cmid: dispatch_cmid.clone(),
            origin: dispatch_origin.clone(),
            trigger: trigger.clone(),
            dispatched_at_ms,
            undelivered_retired: false,
            dispatch_seq: 0,
        };
        let Some(_op_guard) = hub.reserve_in_flight_dispatch_cmid(session_id, &dispatch_cmid)
        else {
            return Err((
                dispatch_cmid,
                "operation id is reserved by an active recovery draft activation",
            ));
        };
        match store.record_prompt_dispatch_if_compatible(&record).await {
            Ok(true) => {}
            Ok(false) => {
                if store
                    .prompt_dispatch(session_id, &dispatch_cmid)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|row| row.undelivered_retired)
                {
                    return Err((dispatch_cmid, "prompt operation id was durably retired"));
                }
                if is_reserved_cmid(&dispatch_cmid) {
                    return Err((
                        dispatch_cmid,
                        "conflicting provenance for reserved message id",
                    ));
                }
                dispatch_cmid = renamed(dispatch_cmid)?;
                record.cmid = dispatch_cmid.clone();
                if let Err(error) = store.record_prompt_dispatch(&record).await {
                    tracing::error!(%error, session = %session_id, "prompt_dispatches write failed");
                    return Err((dispatch_cmid, wait_reason::NOT_STORED));
                }
            }
            Err(error) => {
                tracing::error!(%error, session = %session_id, "prompt_dispatches write failed");
                return Err((dispatch_cmid, wait_reason::NOT_STORED));
            }
        }
    }
    hub.record_prompt_dispatch(
        session_id,
        dispatch_cmid.clone(),
        dispatch_origin,
        trigger,
        dispatched_at_ms,
    );
    Ok((dispatch_cmid, dispatched_at_ms))
}

#[allow(clippy::too_many_arguments)]
async fn finish_dispatch_outcome(
    state: &Arc<AppState>,
    outcome: SyncSendOutcome,
    ownership: Arc<crate::core::DispatchOwnership>,
    session_id: String,
    text: String,
    content: Vec<serde_json::Value>,
    cmid: Option<String>,
    origin: Option<crate::prompt_origin::DeliveryOrigin>,
    initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    explicit: bool,
    claim_token: Option<managed_calls::NoticeDispatchToken>,
    notice_rt: Option<(String, Option<Arc<RemoteRuntime>>)>,
) {
    let hub = &state.hub;
    match outcome {
        SyncSendOutcome::Sent { title } => {
            // The message reached the agent: the latest in-place agent change
            // is now part of the conversation, so Settings loses its Back.
            config_revert::clear(hub, &session_id);
            // Successful sends synchronously enter the runtime pending set.
            // Failed sends retain dispatch ownership until requeue completes.
            // A Send now held meanwhile for another row keeps its wait, and so
            // does a prompt that a disconnect returned since the send.
            hub.finish_sent_dispatch(ownership);
            if let Some(t) = title {
                hub.auto_title(&session_id, t);
            }
        }
        other => {
            if let Some(id) = cmid.as_deref() {
                hub.disarm_pending_echo(&session_id, id);
            }
            let transient_disconnect = matches!(
                &other,
                SyncSendOutcome::SendError(error) if is_transient_machine_disconnect(error)
            );
            managed_calls::after_notice_dispatch_error(
                state,
                &session_id,
                cmid.as_deref(),
                claim_token.as_ref(),
            )
            .await;
            finish_deferred_dispatch(
                hub, other, session_id, text, content, cmid, origin, initiator, explicit,
            );
            rewake_notice_if_reconnected(state, transient_disconnect, notice_rt).await;
        }
    }
}

fn notice_preflight_gate(
    state: &Arc<AppState>,
    plugin_key: Option<&(String, String)>,
    session_id: &str,
    cmid: Option<&str>,
    recovery_none: bool,
) -> Option<SyncSendOutcome> {
    if !cmid.is_some_and(crate::agent_model::is_runtime_ledger_notice_cmid) {
        return None;
    }
    match check_sync_dispatch_gates(state, plugin_key, session_id, cmid, recovery_none) {
        SyncSendOutcome::Ready => None,
        other => Some(other),
    }
}

fn notice_runtime_before_send(
    state: &AppState,
    session_id: &str,
    cmid: Option<&str>,
) -> Option<(String, Option<Arc<RemoteRuntime>>)> {
    let machine_id = cmid
        .filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
        .and_then(|_| state.hub.session_info(session_id))
        .map(|info| info.meta.machine_id)?;
    let runtime = state.runtime_router.runtime(&machine_id);
    Some((machine_id, runtime))
}

async fn rewake_notice_if_reconnected(
    state: &AppState,
    transient_disconnect: bool,
    notice_rt: Option<(String, Option<Arc<RemoteRuntime>>)>,
) {
    // If the Machine reconnected while claim release was awaited, the reconnect
    // scan saw an empty queue; wake the requeued notice now.
    if transient_disconnect
        && let Some((machine_id, runtime_before_send)) = notice_rt
        && let Some(current_runtime) = state.runtime_router.runtime(&machine_id)
        && runtime_before_send
            .as_ref()
            .is_none_or(|prev| !Arc::ptr_eq(prev, &current_runtime))
    {
        managed_calls::wake_notices_for_machine(&state.hub, state.store.as_ref(), &machine_id)
            .await;
    }
}

enum SyncSendOutcome {
    Ready,
    RequeueByFence,
    WakeForAgent(Result<(), String>),
    HandoffRefusal(String),
    Sent { title: Option<String> },
    SendError(String),
}

fn check_sync_dispatch_gates(
    state: &Arc<AppState>,
    plugin_key: Option<&(String, String)>,
    session_id: &str,
    cmid: Option<&str>,
    recovery_none: bool,
) -> SyncSendOutcome {
    let dispatch_fence = state.plugin_lifecycle_fences.read();
    check_sync_dispatch_gates_locked(
        state,
        &dispatch_fence,
        plugin_key,
        session_id,
        cmid,
        recovery_none,
    )
}

fn check_sync_dispatch_gates_locked(
    state: &Arc<AppState>,
    dispatch_fence: &std::collections::HashMap<(String, String), PluginFenceState>,
    plugin_key: Option<&(String, String)>,
    session_id: &str,
    cmid: Option<&str>,
    recovery_none: bool,
) -> SyncSendOutcome {
    if plugin_key
        .and_then(|key| dispatch_fence.get(key))
        .is_some_and(|fence| *fence != PluginFenceState::Installing)
    {
        return SyncSendOutcome::RequeueByFence;
    }
    // A continuation's first message stays queued (visible and cancellable)
    // while its agent launches; reaching Running drains it to that agent. The
    // Provider lifecycle fence above stays held across the launch.
    if recovery_none
        && crate::session_context::waits_for_agent(&state.hub, session_id, cmid)
        && !state.supervisor.has_live_worker(session_id)
    {
        return SyncSendOutcome::WakeForAgent(state.supervisor.wake_for_queued_prompt(session_id));
    }
    // The account gate ran before the asynchronous recovery above; what arrived
    // meanwhile parks the prompt here. Nothing is awaited from here to the send.
    let refusal = provider_accounts::controls::handoff_refusal;
    if let Some(wait) = refusal(&state.accounts, session_id, cmid) {
        return SyncSendOutcome::HandoffRefusal(wait);
    }
    SyncSendOutcome::Ready
}

#[allow(clippy::too_many_arguments)]
fn send_under_dispatch_fence(
    state: &Arc<AppState>,
    plugin_key: Option<&(String, String)>,
    session_id: &str,
    text: &str,
    content: &[serde_json::Value],
    blocks: Vec<ContentBlock>,
    cmid: Option<&String>,
    recovery: Option<crate::supervisor::RecoveryHandoff>,
    explicit_command_id: Option<String>,
) -> SyncSendOutcome {
    let dispatch_fence = state.plugin_lifecycle_fences.read();
    match check_sync_dispatch_gates_locked(
        state,
        &dispatch_fence,
        plugin_key,
        session_id,
        cmid.map(String::as_str),
        recovery.is_none(),
    ) {
        SyncSendOutcome::Ready => {}
        blocked => return blocked,
    }
    let title = first_prompt_title(text, content);
    let trace = state
        .observability
        .dispatch_trace(session_id, cmid.map(String::as_str));
    cache_metrics_api::heartbeat::dispatch(state, session_id, cmid);
    match state.supervisor.send_traced_after_execution_recovery(
        session_id,
        AgentCommand::Prompt(blocks, cmid.cloned(), None),
        trace.clone(),
        recovery,
        explicit_command_id,
    ) {
        Ok(()) => SyncSendOutcome::Sent { title },
        Err(error) => {
            if let Some(trace) = &trace {
                state.observability.finish_delivery_trace(trace, false);
            }
            SyncSendOutcome::SendError(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_deferred_dispatch(
    hub: &Hub,
    outcome: SyncSendOutcome,
    session_id: String,
    text: String,
    content: Vec<serde_json::Value>,
    cmid: Option<String>,
    origin: Option<crate::prompt_origin::DeliveryOrigin>,
    initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    explicit: bool,
) {
    // All return paths go through the Hub's requeue helper, which calls
    // without_preamble (including the exact durable Sol delegation suffix).
    // Do not strip it here as well: a second strip could remove authored text.
    match outcome {
        // Both return the prompt for a condition that clears by itself; an
        // explicit one keeps its intent on its row.
        SyncSendOutcome::RequeueByFence => {
            hub.requeue_dispatch(
                &session_id,
                text,
                content,
                cmid,
                origin,
                initiator,
                explicit,
            );
        }
        SyncSendOutcome::WakeForAgent(Ok(())) => {
            hub.requeue_dispatch(
                &session_id,
                text,
                content,
                cmid,
                origin,
                initiator,
                explicit,
            );
            // The launch may already have reported Running.
            hub.context_state_changed(&session_id);
        }
        SyncSendOutcome::WakeForAgent(Err(error)) => {
            retain_failed_dispatch(
                hub, session_id, text, content, cmid, origin, initiator, &error, explicit,
            );
        }
        SyncSendOutcome::HandoffRefusal(wait) => {
            retain_failed_dispatch(
                hub, session_id, text, content, cmid, origin, initiator, &wait, explicit,
            );
        }
        SyncSendOutcome::SendError(error) => {
            tracing::warn!(session = %session_id, error = %error, "queued dispatch failed");
            retain_failed_dispatch(
                hub, session_id, text, content, cmid, origin, initiator, &error, explicit,
            );
        }
        SyncSendOutcome::Ready | SyncSendOutcome::Sent { .. } => {}
    }
}

/// Restore a prompt that left the durable queue but never reached its runtime.
///
/// Reboot convergence: an `explicit` send returned only because a Machine or
/// resource was not ready yet must be delivered once it is, even when the
/// queue is paused or the session crashed while its host rebooted. Its wait
/// is written first, then the row with its intent (and a held Send now's
/// command) in one queue write, so a crash between them never leaves a
/// paused row without the retry that would send it. An automatic prompt a
/// Machine disconnect returned gets the same retry, under Pause.
#[allow(clippy::too_many_arguments)]
pub fn retain_failed_dispatch(
    hub: &Hub,
    session_id: String,
    text: String,
    content: Vec<serde_json::Value>,
    cmid: Option<String>,
    origin: Option<crate::prompt_origin::DeliveryOrigin>,
    initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    error: &str,
    explicit: bool,
) {
    let reason = error
        .strip_prefix(session_maintenance::WAIT_PREFIX)
        .or_else(|| {
            is_transient_machine_disconnect(error).then(|| {
                tracing::warn!(session = %session_id, error = %error,
                    "queued dispatch deferred until Machine runtime is ready");
                session_maintenance::MACHINE_CONNECTION_WAIT
            })
        });
    // The Hub's queue and its waits are not for a prompt of a session actor.
    let returned = cmid.as_deref().is_some_and(|cmid| {
        let end = ActorPromptEnd::Returned {
            reason: reason.unwrap_or(error).to_owned(),
            keeps_request: explicit && reason.is_some(),
            passes: reason.is_some(),
        };
        hub.end_actor_prompt(&session_id, Of::Message(cmid, None), end)
    });
    if returned && reason.is_some() {
        return;
    }
    if let Some(reason) = reason {
        // A disconnected Machine or missing capacity refused the handoff.
        // Keep the exact automatic row eligible even across a crashed owner.
        session_maintenance::wait_for_dispatch(
            hub,
            &session_id,
            reason,
            cmid.as_deref().filter(|_| !explicit),
        );
        hub.requeue_dispatch(
            &session_id,
            text,
            content,
            cmid,
            origin,
            initiator,
            explicit,
        );
        return;
    }
    let not_stored = !returned && error == wait_reason::NOT_STORED;
    if let Some(cmid) = cmid.as_deref().filter(|_| not_stored) {
        // Before it is back, so that nothing sends it in between.
        hub.keep_for_person(&session_id, cmid);
    }
    // A refusal that is not a wait ends an earlier retry: the prompt stays
    // queued for explicit intervention instead of failing every two seconds.
    // A Send now held meanwhile for another row keeps the wait it needs. This
    // comes before the row, which lets the next dispatch begin its own wait.
    if !not_stored {
        hub.clear_resource_wait_unless_held(&session_id);
    }
    if !returned {
        hub.requeue_prompt(&session_id, text, content, cmid, origin, initiator);
    }
    // Restore-timeout holds already explain the queue and the next step.
    // Prefixing "send failed:" makes a protective refusal look like a
    // transport crash.
    let message = if crate::provider_behavior::is_session_restore_timeout_error(error) {
        error.to_owned()
    } else {
        format!("send failed: {error}")
    };
    hub.broadcast_error(Some(session_id), message);
}

#[cfg(test)]
mod sol_delivery_tests {
    use super::*;
    use crate::prompt_origin::DeliveryOrigin;
    use cowboy::sol_delegation_delivery::{self, Claim, DeliveryState};
    use serde_json::json;

    #[tokio::test]
    async fn sol_delegation_dispatch_preserves_provenance_and_strips_only_old_suffix() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let id = "parent";
        fixture.add(id, "claude-code", false).await;
        sol_delegation::seed_legacy_setting(state, id, true).await;
        let (old, _) = record_dispatch_provenance(
            state,
            id,
            Some("collision".into()),
            DeliveryOrigin::Owner,
            DeliveryOrigin::Owner,
        )
        .await
        .unwrap();
        assert_eq!(old, "collision");
        let peer = DeliveryOrigin::peer("another-session");
        let (cmid, clear_order) =
            prepare_dispatch_delivery(state, id, Some(old), peer.clone(), peer.clone())
                .await
                .unwrap();
        assert_ne!(cmid, "collision");
        assert!(clear_order.is_none());
        let key = sol_delegation_delivery::key(id);
        let store = state.store.as_ref().unwrap();
        assert!(store.get_setting(&key).await.unwrap().is_none());
        assert!(store.prompt_dispatch(id, &cmid).await.unwrap().is_some());

        // Model a predecessor's already-claimed send, re-observed after
        // upgrade. Dispatch keeps its provenance and exact claim, but does
        // not append a delta to the recovered prompt again.
        let claim = DeliveryState {
            claimed: Some(Claim {
                cmid: cmid.clone(),
                target: true,
                text: "<system-reminder>\nCowboy delegation: legacy suffix\n</system-reminder>"
                    .into(),
            }),
            ..Default::default()
        };
        let reminder = &claim.claimed.as_ref().unwrap().text;
        store.put_setting(&key, &json!(claim)).await.unwrap();
        state.hub.load_settings(vec![(key.clone(), json!(claim))]);
        let (retry, clear_order) =
            prepare_dispatch_delivery(state, id, Some(cmid.clone()), peer.clone(), peer)
                .await
                .unwrap();
        assert_eq!(retry, cmid);
        assert!(clear_order.is_some());
        let original = vec![json!({"type":"text","text":"plan this"})];
        let sent = crate::session_context::prompt_content(
            &state.hub,
            id,
            Some(&cmid),
            vec![
                ContentBlock::from("plan this".to_owned()),
                ContentBlock::from(reminder.clone()),
            ],
        )
        .unwrap();
        assert_eq!(sent, original);
        drop(clear_order);

        let returned = vec![original[0].clone(), json!({"type":"text","text":reminder})];
        finish_deferred_dispatch(
            &state.hub,
            SyncSendOutcome::RequeueByFence,
            id.to_owned(),
            format!("plan this\n{reminder}"),
            returned,
            Some(cmid.clone()),
            None,
            None,
            true,
        );
        let (queue, _) = state.hub.queue_and_drafts(id, |_| true).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some(cmid.as_str()));
        assert_eq!(queue[0].content, original);
        assert_eq!(queue[0].text, "plan this");
        assert_eq!(state.hub.setting(&key), Some(json!(claim)));
    }

    #[tokio::test]
    async fn sol_delegation_dispatch_recovers_confirmation_without_claiming_the_next_prompt() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let id = "parent";
        fixture.add(id, "claude-code", false).await;
        let (cmid, _) = record_dispatch_provenance(
            state,
            id,
            Some("legacy".into()),
            DeliveryOrigin::Owner,
            DeliveryOrigin::Owner,
        )
        .await
        .unwrap();
        let claim = DeliveryState {
            claimed: Some(Claim {
                cmid: cmid.clone(),
                target: true,
                text: "legacy reminder".into(),
            }),
            ..Default::default()
        };
        let key = sol_delegation_delivery::key(id);
        state.hub.set_pending_echo_blocks(id, &cmid, 2);
        for (tag, text) in [(Some(cmid), "message"), (None, "legacy reminder")] {
            state.hub.push_tagged_from_worker(id, Event::Update {
                update: json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":text}}),
            }, tag);
        }
        state.hub.push(id, Event::Update {
            update: json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}),
        });
        // Restore the legacy claim after its answer has landed, as at restart.
        let store = state.store.as_ref().unwrap();
        store.put_setting(&key, &json!(claim)).await.unwrap();
        state.hub.load_settings(vec![(key.clone(), json!(claim))]);
        let (next, order) = prepare_dispatch_delivery(
            state,
            id,
            Some("next".into()),
            DeliveryOrigin::Owner,
            DeliveryOrigin::Owner,
        )
        .await
        .unwrap();
        drop(order);
        assert_eq!(next, "next");
        let confirmed = DeliveryState {
            delivered: Some(true),
            claimed: None,
            ..claim
        };
        assert_eq!(state.hub.setting(&key), Some(json!(confirmed)));
        assert_eq!(
            store.get_setting(&key).await.unwrap(),
            Some(json!(confirmed))
        );
    }

    #[tokio::test]
    async fn p10_wake_admission_waiting_for_resources_refusal_retries_cleanly() {
        use crate::store::admission_ledger::{P10FreezeRequest, P10HardKind, P10UnfreezeRequest};
        use std::sync::atomic::{AtomicBool, Ordering};

        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let frozen = store
            .p10_freeze_admission(&P10FreezeRequest {
                scope: crate::supervisor::p10::P10_SCOPE_GLOBAL.into(),
                capability: crate::supervisor::p10::P10_CAP_DELIVER.into(),
                reason: "r3-wake-test".into(),
                in_flight_drained: true,
                min_reader_schema: 1,
                now_ms: 100_000,
            })
            .await
            .unwrap();
        store
            .p10_unfreeze_admission(&P10UnfreezeRequest {
                scope: crate::supervisor::p10::P10_SCOPE_GLOBAL.into(),
                capability: crate::supervisor::p10::P10_CAP_DELIVER.into(),
                expected_freeze_epoch: frozen.freeze_epoch,
                evidence_digest: "e".repeat(64),
                evidence_observed_at_ms: 100_500,
                explicit_unfreeze: true,
                enable_enforcement: true,
                now_ms: 101_000,
            })
            .await
            .unwrap();
        store
            .execute_for_test(
                "INSERT INTO users(id, username, password_algo, password_hash) \
                 VALUES ('alice', 'alice', 'argon2id', 'hash') ON CONFLICT DO NOTHING",
            )
            .await
            .unwrap();
        store
            .execute_for_test(
                "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
                 VALUES ('local', 'Local', 'local', 'linux', 'x86_64') ON CONFLICT DO NOTHING",
            )
            .await
            .unwrap();

        let id = "sess-r3-wake-wait";
        let meta: crate::core::SessionMeta = serde_json::from_value(json!({
            "id": id,
            "provider": "custom-test",
            "machine_id": "local",
            "cwd": "/tmp",
            "title": "Wake wait test",
            "status": "running",
            "owner_user_id": "alice",
            "provider_version": "1.0.0",
            "provider_generation_digest": "sha256:gen-r3-1"
        }))
        .unwrap();
        store.insert_session(&meta).await.unwrap();
        assert!(state.hub.project_persisted_session(meta));

        // Register a mock RemoteRuntime on "local" with NO worker yet so
        // `delivery_admission` invokes `wake_admission`.
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![]);
        state.runtime_router.install("local".into(), runtime);

        let block_wake = Arc::new(AtomicBool::new(true));
        let block_flag = Arc::clone(&block_wake);
        state
            .supervisor
            .set_wake_admission(Arc::new(move |_session_id| {
                if block_flag.load(Ordering::SeqCst) {
                    Err(format!(
                        "{}all worker slots are occupied",
                        super::super::session_maintenance::WAIT_PREFIX
                    ))
                } else {
                    Ok(Box::new(()))
                }
            }));

        let cmid = "api:r3-wake-prompt-1";
        let blocks = vec![ContentBlock::from("hello after wake".to_owned())];
        // Attempt 1: wake_admission refuses with "Waiting for resources: ...".
        let first = dispatch_with_p10_guard(
            state,
            None,
            id,
            "hello after wake",
            &[],
            blocks.clone(),
            cmid,
            None,
            None,
            None,
        )
        .await;
        match first {
            SyncSendOutcome::SendError(ref msg) => {
                assert!(
                    msg.starts_with(super::super::session_maintenance::WAIT_PREFIX),
                    "expected WAIT_PREFIX, got {msg}"
                );
            }
            SyncSendOutcome::Sent { .. } => panic!("unexpected Sent"),
            SyncSendOutcome::RequeueByFence => panic!("unexpected RequeueByFence"),
            SyncSendOutcome::WakeForAgent(r) => panic!("unexpected WakeForAgent({r:?})"),
            SyncSendOutcome::HandoffRefusal(r) => panic!("unexpected HandoffRefusal({r})"),
            SyncSendOutcome::Ready => panic!("unexpected Ready"),
        }

        // Must NOT leak a slot or latch an Unknown reservation.
        let exp1 = store
            .p10_pool_exposure(
                "alice",
                &format!("session:{id}"),
                "active",
                P10HardKind::Concurrency,
                64,
            )
            .await
            .unwrap();
        assert_eq!(exp1.held, 0);
        assert_eq!(exp1.uncertain_held, 0);

        // Attempt 2: capacity frees up -> same prompt cmid delivers cleanly!
        block_wake.store(false, Ordering::SeqCst);
        let second = dispatch_with_p10_guard(
            state,
            None,
            id,
            "hello after wake",
            &[],
            blocks,
            cmid,
            None,
            None,
            None,
        )
        .await;
        match second {
            SyncSendOutcome::Sent { .. } => {}
            SyncSendOutcome::SendError(err) => {
                panic!("retry after Waiting for resources failed with SendError: {err}")
            }
            SyncSendOutcome::HandoffRefusal(r) => {
                panic!("retry after Waiting for resources failed with HandoffRefusal: {r}")
            }
            _ => panic!("retry after Waiting for resources returned unexpected outcome"),
        }
        let exp2 = store
            .p10_pool_exposure(
                "alice",
                &format!("session:{id}"),
                "active",
                P10HardKind::Concurrency,
                64,
            )
            .await
            .unwrap();
        assert_eq!(exp2.held, 0);
        assert_eq!(exp2.uncertain_held, 0);
        assert_eq!(exp2.settled, 0);
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::Semaphore;

    type Started = Arc<parking_lot::Mutex<Vec<usize>>>;

    /// The dispatcher with sends that note their start and then wait for a
    /// permit of `finish`. Number 100 and above panics instead.
    struct Fake {
        tx: mpsc::Sender<usize>,
        stop: watch::Sender<bool>,
        places: Arc<Semaphore>,
        started: Started,
        finish: Arc<Semaphore>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Fake {
        fn start() -> Self {
            let (tx, rx) = mpsc::channel(100);
            let (stop, shutdown) = watch::channel(false);
            let places = Hub::new().dispatch_places();
            let (started, finish) = (Started::default(), Arc::new(Semaphore::new(0)));
            let (note, wait) = (Arc::clone(&started), Arc::clone(&finish));
            let send = move |n: usize, place| {
                let (note, wait) = (Arc::clone(&note), Arc::clone(&wait));
                async move {
                    let _place = place;
                    note.lock().push(n);
                    wait.acquire().await.unwrap().forget();
                    assert!(n < 100, "as a test wants it");
                }
            };
            let task = tokio::spawn(dispatch_in_places(rx, shutdown, Arc::clone(&places), send));
            Self {
                tx,
                stop,
                places,
                started,
                finish,
                task,
            }
        }

        /// Time enough for everything that can happen now.
        async fn settled(&self) -> Vec<usize> {
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.started.lock().clone()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn thirty_two_prompts_are_sent_at_once_and_in_order() {
        let fake = Fake::start();
        for n in 0..40 {
            fake.tx.send(n).await.unwrap();
        }
        assert_eq!(fake.settled().await, (0..32).collect::<Vec<_>>());
        assert_eq!(fake.tx.capacity(), 92, "the others stay in the channel");
        for more in 33..=40 {
            fake.finish.add_permits(1);
            assert_eq!(fake.settled().await, (0..more).collect::<Vec<_>>());
        }
        fake.finish.add_permits(32);
        fake.settled().await;
        assert_eq!(fake.places.available_permits(), 32);
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_or_a_dropped_dispatcher_gives_its_places_back() {
        let fake = Fake::start();
        for n in 100..132 {
            fake.tx.send(n).await.unwrap();
        }
        fake.tx.send(1).await.unwrap();
        assert_eq!(fake.settled().await.len(), 32);
        fake.finish.add_permits(32);
        assert_eq!(fake.settled().await.last(), Some(&1), "it goes on");
        assert_eq!(fake.places.available_permits(), 31);
        fake.task.abort();
        fake.settled().await;
        assert_eq!(fake.places.available_permits(), 32);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_still_hands_over_what_is_in_the_channel() {
        let fake = Fake::start();
        for n in 0..40 {
            fake.tx.send(n).await.unwrap();
        }
        assert_eq!(fake.settled().await.len(), 32);
        fake.stop.send_replace(true);
        fake.finish.add_permits(40);
        fake.task.await.unwrap();
        assert_eq!(fake.started.lock().len(), 40);
        assert_eq!(fake.places.available_permits(), 32);
    }

    #[tokio::test(start_paused = true)]
    async fn the_dispatcher_waits_while_others_have_every_place() {
        let fake = Fake::start();
        let others = fake.places.acquire_many(32).await.unwrap();
        fake.tx.send(0).await.unwrap();
        fake.tx.send(1).await.unwrap();
        assert_eq!(fake.settled().await, [0; 0]);
        assert_eq!(fake.tx.capacity(), 98, "taken without a place");
        drop(others);
        assert_eq!(fake.settled().await, [0, 1]);
    }

    #[tokio::test]
    async fn the_hub_gives_one_prompt_of_a_session_at_a_time() {
        let hub = Hub::new();
        let owner = crate::prompt_origin::RequestCaller::Person;
        let (tx, mut rx) = mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        for id in ["a", "b"] {
            let origin = crate::model::SessionOrigin::Api;
            let provider = "codex".to_owned();
            hub.create_local_session(id.into(), provider, "/tmp".into(), id.into(), origin, false);
            hub.set_status(id, Status::Running, None);
        }
        for (session, id) in [("a", "a1"), ("a", "a2"), ("b", "b1")] {
            hub.submit(session, id.into(), vec![], Some(id.into()), &owner);
        }
        let (first, second) = (rx.try_recv().unwrap(), rx.try_recv().unwrap());
        assert_eq!([&*first.text, &*second.text], ["a1", "b1"]);
        assert!(rx.try_recv().is_err(), "a2 waits for the turn of a1");
    }
}
