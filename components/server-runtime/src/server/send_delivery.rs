//! Native current-turn delivery. Admission survives disconnects and crashes;
//! an unresolved admission is observation-only, never a replay instruction.
use super::*;
use crate::core::PAUSE_NEEDS_A_PERSON;
use crate::store::agent_api_operations::Admission;
use std::time::Duration;

#[cfg(test)]
mod actor_tests;
mod holds;
pub use holds::{RESTORED, release_restored, settle_message, take_message};

static IN_FLIGHT: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(16)));

static POLICY_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// No queue can be held for an interrupting message while the result lives.
#[cfg(test)]
pub(super) async fn stall_holds() -> tokio::sync::MutexGuard<'static, ()> {
    POLICY_WRITES.lock().await
}

fn policy_key(session: &str) -> String {
    format!(
        "{}{session}",
        crate::core::settings_keys::SESSION_DELIVERY_POLICY_PREFIX
    )
}

pub fn policy(hub: &Hub, session: &str) -> crate::send_delivery::DeliveryPolicy {
    hub.setting(&policy_key(session))
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

pub async fn set_policy(
    State(state): State<Arc<AppState>>,
    Path(session): Path<String>,
    Json(request): Json<crate::send_delivery::DeliveryPolicy>,
) -> Response {
    // A detached transaction finishes even when the initiating client closes
    // the picker. CAS makes a lost reply observable without overwriting a newer
    // preference. Settings never acquire or wake a worker.
    match tokio::spawn(async move {
        let _guard = POLICY_WRITES.lock().await;
        if state.hub.session_info(&session).is_none() {
            return StatusCode::NOT_FOUND.into_response();
        }
        let Some(store) = state.store.as_ref() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let key = policy_key(&session);
        let expected = state.hub.setting(&key);
        let current = policy(&state.hub, &session);
        if current.revision != request.revision {
            return (StatusCode::CONFLICT, Json(current)).into_response();
        }
        let Some(revision) = current.revision.checked_add(1) else {
            return StatusCode::CONFLICT.into_response();
        };
        let saved = crate::send_delivery::DeliveryPolicy {
            mode: request.mode,
            revision,
        };
        let value = serde_json::to_value(&saved).expect("delivery policy serializes");
        match store
            .compare_and_put_setting(&key, expected.as_ref(), &value)
            .await
        {
            Ok(true) => {
                // Already durable: do not enqueue a second write behind other
                // mutations. The persisted snapshot is loaded on restart.
                state.hub.load_settings(vec![(key, value)]);
                Json(saved).into_response()
            }
            Ok(false) => StatusCode::CONFLICT.into_response(),
            Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    })
    .await
    {
        Ok(response) => response,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

/// Persist a Controller dispatch origin record (durable store + Hub cache)
/// before handing a direct prompt or steer to a worker. Fails closed when a
/// store is configured and refuses the write.
pub async fn record_steer_dispatch(
    state: &AppState,
    session: &str,
    cmid: &str,
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<(), String> {
    record_steer_dispatch_in(&state.hub, state.store.as_ref(), session, cmid, caller).await
}

pub(crate) async fn record_steer_dispatch_in(
    hub: &Hub,
    store: Option<&Store>,
    session: &str,
    cmid: &str,
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<(), String> {
    let Some(_op_guard) = hub.reserve_in_flight_dispatch_cmid(session, cmid) else {
        return Err("operation id is reserved by an active recovery draft activation".to_owned());
    };
    let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
    let dispatched_at_ms = chrono::Utc::now().timestamp_millis();
    if hub
        .prompt_dispatch_record(session, cmid)
        .is_some_and(|existing| existing.origin != origin)
    {
        return Err("conflicting dispatch provenance for message id".to_owned());
    }
    if let Some(store) = store {
        let record = crate::prompt_origin::PromptDispatchRecord {
            session_id: session.to_owned(),
            cmid: cmid.to_owned(),
            origin: origin.clone(),
            trigger: origin.clone(),
            dispatched_at_ms,
            undelivered_retired: false,
            dispatch_seq: 0,
        };
        let compatible = store
            .record_prompt_dispatch_if_compatible(&record)
            .await
            .map_err(|_| "dispatch provenance store unavailable".to_owned())?;
        if !compatible {
            return Err("conflicting dispatch provenance for message id".to_owned());
        }
    }
    hub.record_prompt_dispatch(
        session,
        cmid.to_owned(),
        origin.clone(),
        origin,
        dispatched_at_ms,
    );
    Ok(())
}

/// Durably record dispatch origin and begin a current-turn / next-checkpoint
/// steer. Used by async HTTP and Agent API entry points.
#[allow(clippy::too_many_arguments)]
pub async fn begin_recorded(
    state: &AppState,
    session: &str,
    caller: &crate::prompt_origin::RequestCaller,
    text: &str,
    content: &[serde_json::Value],
    cmid: String,
    target: Option<&crate::send_delivery::DeliveryTarget>,
    next_checkpoint: bool,
) -> Result<crate::remote_runtime::SteeringDelivery, String> {
    record_steer_dispatch(state, session, &cmid, caller).await?;
    let outcome = begin(
        state,
        session,
        caller,
        text,
        content,
        cmid.clone(),
        target,
        next_checkpoint,
    );
    if outcome.is_err() {
        state.hub.disarm_pending_echo(session, &cmid);
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
pub fn begin(
    state: &AppState,
    session: &str,
    caller: &crate::prompt_origin::RequestCaller,
    text: &str,
    content: &[serde_json::Value],
    cmid: String,
    target: Option<&crate::send_delivery::DeliveryTarget>,
    next_checkpoint: bool,
) -> Result<crate::remote_runtime::SteeringDelivery, String> {
    if state.hub.is_cmid_reserved_for_recovery(session, &cmid) {
        return Err("operation id is reserved by an active recovery draft activation".into());
    }
    if state.hub.needs_person(session, caller) {
        return Err(PAUSE_NEEDS_A_PERSON.into());
    }
    if state.hub.held_after_restore(session) {
        return Err(holds::RESTORED.into());
    }
    let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
    if state
        .hub
        .prompt_dispatch_record(session, &cmid)
        .is_some_and(|existing| existing.origin != origin)
    {
        return Err("conflicting dispatch provenance for message id".into());
    }
    if crate::session_context::pending(&state.hub, session) {
        return Err("Context changes are pending. Wait for this turn to finish, then send normally, or cancel those changes.".into());
    }
    if let Some(refusal) =
        super::provider_accounts::retirement::session_refusal(&state.accounts, session)
    {
        return Err(refusal.into());
    }
    // Steering reaches the running worker without the dispatcher's gates.
    if let Some(reason) = super::provider_accounts::controls::claude_hold(&state.accounts, session)
    {
        return Err(reason);
    }
    let blocks = build_prompt_blocks(text, content).ok_or("empty prompt")?;
    let fences = state.plugin_lifecycle_fences.read();
    if let Some(refusal) = provider_fence_key_for_session(&state.hub, session)
        .as_ref()
        .and_then(|key| fences.get(key))
        .and_then(|fence| provider_fence_refusal(*fence))
    {
        return Err(refusal.into());
    }
    let info = state.hub.session_info(session).ok_or("unknown session")?;
    if !info.meta.supports_current_turn {
        return Err("current-turn delivery is not supported by this running worker".into());
    }
    if info.meta.status != Status::Busy {
        return Err("there is no current turn; choose next_turn".into());
    }
    state.hub.record_prompt_dispatch(
        session,
        cmid.clone(),
        origin.clone(),
        origin.clone(),
        chrono::Utc::now().timestamp_millis(),
    );
    let delivery = match state.supervisor.start_steer(
        session,
        blocks
            .into_iter()
            .map(|block| serde_json::to_value(block).expect("ACP content serializes"))
            .collect(),
        cmid.clone(),
        target,
        next_checkpoint,
    ) {
        Ok(delivery) => delivery,
        Err(error) => {
            state.hub.disarm_pending_echo(session, &cmid);
            return Err(error);
        }
    };
    if origin.is_owner() {
        state.hub.notify_human_turn(session);
    }
    // A steered message is sent too: it ends the Back window.
    super::config_revert::clear(&state.hub, session);
    Ok(delivery)
}

pub fn result(outcome: &str) -> serde_json::Value {
    let status = match outcome {
        "injected" => "injected",
        "not_delivered" | "unsupported" => "not_delivered",
        _ => "unknown",
    };
    serde_json::json!({"status":status,"delivery":"current_turn"})
}

fn pending_result() -> serde_json::Value {
    serde_json::json!({"status":"pending","outcome":"unknown"})
}

pub const RELEASE_NEEDS_A_PERSON: &str = "A person must decide about this hold: look at the conversation, then release it in the app. Nothing was changed.";

#[derive(Deserialize)]
#[serde(untagged)]
pub enum ReleaseHold {
    Message(HeldMessage),
    AutomaticPrompts(AutomaticPrompts),
}

/// The message that holds the queue.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldMessage {
    operation: String,
}

/// The holds of the storm guard that the person saw.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomaticPrompts {
    automatic_prompts: Vec<i64>,
}

pub const PROMPTS_NEED_THE_OWNER: &str = "Only the owner of this session can let its automatic prompts go on, signed in to the app. Nothing was changed.";

/// Let the automatic prompts of a session go on that the storm guard holds. A person
/// at the app does it, and no program with that person's credential.
async fn release_automatic(
    state: &AppState,
    authenticated: &AuthenticatedProductRequest,
    session: &str,
    holds: Vec<i64>,
) -> Response {
    let info = state.hub.session_info(session);
    let owner = info.and_then(|info| info.meta.owner_user_id);
    if !authenticated.is_signed_in_person()
        || owner.as_deref() != Some(&authenticated.principal.user_id)
    {
        return (StatusCode::FORBIDDEN, PROMPTS_NEED_THE_OWNER).into_response();
    }
    let Some(actors) = state.session_maintenance.commands.actors() else {
        return StatusCode::NO_CONTENT.into_response();
    };
    match actors.release_prompts(session, holds).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            tracing::warn!(session, %error, "the automatic prompts were not released");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

/// What the client shows while the automatic prompts of a session wait for its owner.
async fn automatic_prompts(state: &AppState, info: &crate::core::SessionInfo) -> serde_json::Value {
    let Some(actors) = state.session_maintenance.commands.actors() else {
        return serde_json::Value::Null;
    };
    let holds = match actors.held_prompts(&info.meta.id).await {
        Ok(holds) if !holds.is_empty() => holds,
        Ok(_) => return serde_json::Value::Null,
        Err(error) => {
            tracing::warn!(session = info.meta.id, %error, "the held prompts cannot be read");
            return serde_json::Value::Null;
        }
    };
    let vendor = crate::supervisor::p10::EgressVendor::from_provider(&info.meta.provider);
    serde_json::json!({
        "holds": holds,
        "claude": vendor == crate::supervisor::p10::EgressVendor::Anthropic,
    })
}

/// The message that holds the queue may have arrived, so only a person decides
/// what follows. The running send gives its own hold back by [`holds::release`].
pub async fn release(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session): Path<String>,
    Json(request): Json<ReleaseHold>,
) -> Response {
    let request = match request {
        ReleaseHold::Message(message) => message,
        ReleaseHold::AutomaticPrompts(prompts) => {
            let holds = prompts.automatic_prompts;
            return release_automatic(&state, &authenticated, &session, holds).await;
        }
    };
    if !authenticated.caller.is_person() {
        return (StatusCode::FORBIDDEN, RELEASE_NEEDS_A_PERSON).into_response();
    }
    let _guard = POLICY_WRITES.lock().await;
    // Compatibility gating can hide a still-active turn (including a native
    // cycle while Hub reports Running). Losing a delivery target does not
    // itself prove that the worker is idle.
    let legacy_drain_has_turn = state
        .hub
        .session_info(&session)
        .and_then(|info| state.runtime_router.runtime(&info.meta.machine_id))
        .and_then(|runtime| runtime.worker_snapshot(&session))
        .is_some_and(|worker| {
            !worker.draining_current_turn_supported() && worker.delivery_turn_id().is_some()
        });
    if state.hub.delivery_hold(&session).as_deref() != Some(&request.operation)
        || state.hub.status(&session) != Some(Status::Running)
        || state.supervisor.delivery_controls(&session).version == 0
        || state.supervisor.delivery_target(&session).is_some()
        || legacy_drain_has_turn
    {
        return (
            StatusCode::CONFLICT,
            "Hold release requires the matching operation and an idle worker",
        )
            .into_response();
    }
    if holds::release_by(&state, &session, &request.operation, true).await {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}

pub(super) async fn interrupt_once(
    state: &AppState,
    session: &str,
    caller: &crate::prompt_origin::RequestCaller,
    request: &SessionPromptRequest,
) -> serde_json::Value {
    let refuse = |error: &str| serde_json::json!({"status":"not_delivered","error":error});
    let Some(target) = request.target.as_ref() else {
        return refuse("interrupt requires an exact turn target");
    };
    let operation = request.operation.as_deref().expect("validated operation");
    if build_prompt_blocks(&request.text, &request.content).is_none() {
        return refuse("empty prompt");
    }
    if state.hub.needs_person(session, caller) {
        return refuse(PAUSE_NEEDS_A_PERSON);
    }
    // Before any hold or cancellation: the replacement could only park.
    if let Some(refusal) =
        super::provider_accounts::retirement::session_refusal(&state.accounts, session)
    {
        return refuse(refusal);
    }
    if let Some(reason) = super::provider_accounts::controls::claude_hold(&state.accounts, session)
    {
        return refuse(&reason);
    }
    // Nor may a turn be cancelled for a message the Trash then refuses.
    if state.hub.trash_refuses_interrupt(session, operation) {
        return refuse(session_trash::TRASHED_REFUSAL);
    }
    if state.supervisor.delivery_target(session).as_ref() != Some(target) {
        return refuse("the captured turn has changed");
    }
    if let Err(reason) = holds::hold(state, session, operation).await {
        return refuse(reason);
    }
    // The account can be refused during that write. From here to the
    // cancellation nothing is awaited.
    if let Some(reason) = super::provider_accounts::controls::claude_hold(&state.accounts, session)
    {
        holds::release(state, session, operation).await;
        return refuse(&reason);
    }
    let effect = {
        let fences = state.plugin_lifecycle_fences.read();
        if let Some(refusal) = provider_fence_key_for_session(&state.hub, session)
            .as_ref()
            .and_then(|key| fences.get(key))
            .and_then(|fence| provider_fence_refusal(*fence))
        {
            Err(refusal.to_owned())
        } else {
            state
                .supervisor
                .start_cancel_turn(session, target, operation.to_owned())
        }
    };
    let effect = match effect {
        Ok(effect) => effect,
        Err(error) => {
            holds::release(state, session, operation).await;
            return refuse(&error);
        }
    };
    match effect.outcome().await.as_str() {
        "not_delivered" | "unsupported" => {
            holds::release(state, session, operation).await;
            return refuse("the captured turn could not be cancelled");
        }
        "cancel_requested" => {}
        _ => {
            return serde_json::json!({"status":"unknown","error":"Cancellation acknowledgement is unknown; queue held."});
        }
    }
    let deadline = tokio::time::Instant::now() + interrupt_turn_settle_grace(state, session);
    loop {
        match state.supervisor.delivery_turn_finished(session, target) {
            Ok(true) => break,
            Ok(false) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await
            }
            _ => {
                return serde_json::json!({"status":"unknown","error":"Turn settlement is unknown; queue held."});
            }
        }
    }
    send_replacement(state, session, operation, caller, request).await
}

/// Send the message that interrupted the turn, now that the turn has ended.
async fn send_replacement(
    state: &AppState,
    session: &str,
    operation: &str,
    caller: &crate::prompt_origin::RequestCaller,
    request: &SessionPromptRequest,
) -> serde_json::Value {
    let of_actor = state.hub.is_actor_session(session);
    // The hold of an actor's session is no setting.
    let _guard = match of_actor {
        true => None,
        false => Some(POLICY_WRITES.lock().await),
    };
    {
        let fences = state.plugin_lifecycle_fences.read();
        if provider_fence_key_for_session(&state.hub, session)
            .as_ref()
            .and_then(|key| fences.get(key))
            .and_then(|fence| provider_fence_refusal(*fence))
            .is_some()
        {
            return serde_json::json!({"status":"unknown","error":"Provider maintenance began after cancellation; queue held."});
        }
        if !of_actor
            && state.hub.dispatch_interrupt_once(
                session,
                operation,
                request.text.clone(),
                request.content.clone(),
                caller,
            )
        {
            return serde_json::json!({"status":"submitted"});
        }
    }
    // The dispatcher looks at the maintenance again before the prompt leaves.
    if of_actor && holds::replace(state, session, operation, caller, request).await {
        return serde_json::json!({"status":"submitted"});
    }
    // Certain, unlike the other refusals: the session went to the Trash while
    // its turn was being cancelled, and the message was not sent.
    if state.hub.trash_refuses_interrupt(session, operation) {
        holds::release(state, session, operation).await;
        return serde_json::json!({"status":"not_delivered","error":session_trash::TRASHED_REFUSAL});
    }
    serde_json::json!({"status":"unknown","error":"Replacement admission is unresolved; queue held."})
}

pub(crate) fn interrupt_turn_settle_grace(state: &AppState, session: &str) -> Duration {
    Duration::from_secs(30).max(force_cancel_grace(state, session))
}

fn operation_key(operation: &str) -> Option<String> {
    (!operation.is_empty()
        && operation.len() <= 128
        && !crate::agent_model::is_reserved_call_notice_cmid(operation)
        && operation
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte)))
    .then(|| format!("send:{operation}"))
}

/// The message ID that a row takes when it joins a turn. The message that ends a
/// turn becomes a prompt under the operation's own ID.
fn row_message(request: &SessionPromptRequest) -> String {
    let operation = request.operation.as_deref().unwrap_or_default();
    if request.delivery == Some(crate::send_delivery::SendDelivery::Interrupt) {
        format!("{}{operation}", holds::CONSUMED)
    } else {
        operation.to_owned()
    }
}

const TARGET_CHANGED: &str = "the captured turn has changed";

fn steer_preflight_refusal(
    state: &AppState,
    session: &str,
    request: &SessionPromptRequest,
) -> Option<&'static str> {
    if build_prompt_blocks(&request.text, &request.content).is_none() {
        return Some("empty prompt");
    }
    if let Some(refusal) =
        super::provider_accounts::retirement::session_refusal(&state.accounts, session)
    {
        return Some(refusal);
    }
    if request.delivery == Some(crate::send_delivery::SendDelivery::Interrupt) {
        let Some(target) = request.target.as_ref() else {
            return Some("interrupt requires an exact turn target");
        };
        if state.supervisor.delivery_target(session).as_ref() != Some(target) {
            return Some(TARGET_CHANGED);
        }
    } else if let Some(target) = request.target.as_ref()
        && state.supervisor.delivery_target(session).as_ref() != Some(target)
    {
        return Some(TARGET_CHANGED);
    }
    None
}

/// How long a steer waits for its named turn to start taking input. Kept below
/// the Web client's 35-second receipt deadline.
const TURN_OPENING_WINDOW: Duration = Duration::from_secs(20);

/// The captured turn cannot take this message any more, or never began to, and
/// nothing reached the agent. The sender may run it as the next turn instead.
const TURN_UNAVAILABLE: &str = "turn_unavailable";

fn turn_unavailable(mut receipt: serde_json::Value) -> serde_json::Value {
    receipt["reason"] = serde_json::json!(TURN_UNAVAILABLE);
    receipt
}

fn target_is_live(
    state: &AppState,
    session: &str,
    target: &crate::send_delivery::DeliveryTarget,
) -> bool {
    state.hub.status(session) == Some(Status::Busy)
        && state.supervisor.delivery_target(session).as_ref() == Some(target)
}

/// Deliver into exactly the captured turn. A session is Busy as soon as the
/// worker hands the prompt over, but an agent takes steering only once it has
/// opened that turn, seconds later for a cold context. Its refusal proves that
/// nothing was delivered, so the same message is offered again while the same
/// turn is still current. An unknown outcome is never repeated.
async fn steer_into_target(
    state: &AppState,
    session: &str,
    caller: &crate::prompt_origin::RequestCaller,
    request: &SessionPromptRequest,
    operation: &str,
) -> serde_json::Value {
    let target = request
        .target
        .clone()
        .or_else(|| state.supervisor.delivery_target(session));
    let cmid = request
        .operation
        .clone()
        .unwrap_or_else(|| operation.to_owned());
    let deadline = tokio::time::Instant::now() + TURN_OPENING_WINDOW;
    let mut delay = Duration::from_millis(150);
    loop {
        let effect = begin_recorded(
            state,
            session,
            caller,
            &request.text,
            &request.content,
            cmid.clone(),
            target.as_ref(),
            request.delivery == Some(crate::send_delivery::SendDelivery::NextCheckpoint),
        )
        .await;
        let live = || {
            target
                .as_ref()
                .is_some_and(|target| target_is_live(state, session, target))
        };
        let outcome = match effect {
            Ok(effect) => effect.outcome().await,
            Err(error) => {
                let receipt = serde_json::json!({"status":"not_delivered","delivery":"current_turn","error":error});
                return if live() {
                    receipt
                } else {
                    turn_unavailable(receipt)
                };
            }
        };
        if outcome != "not_delivered" {
            return result(&outcome);
        }
        if !live() || tokio::time::Instant::now() + delay >= deadline {
            return turn_unavailable(result(&outcome));
        }
        tokio::time::sleep(delay).await;
        if !live() {
            return turn_unavailable(result(&outcome));
        }
        delay = (delay * 2).min(Duration::from_secs(1));
    }
}

async fn execute_p10_guarded_steer(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    request: &SessionPromptRequest,
    session: &str,
    caller: &crate::prompt_origin::RequestCaller,
    operation: &str,
) -> serde_json::Value {
    let guard =
        match super::session_create_replay::p10_gate_current_turn_steer(state, meta, operation)
            .await
        {
            Ok(guard) => guard,
            Err((_, msg)) => {
                return serde_json::json!({
                    "status": "not_delivered",
                    "delivery": request.delivery,
                    "operation": request.operation,
                    "error": msg,
                });
            }
        };
    if let Some(refusal) = steer_preflight_refusal(state, session, request) {
        super::session_create_replay::p10_settle_status(
            state,
            guard.as_ref(),
            operation,
            StatusCode::CONFLICT,
            false,
        )
        .await;
        let receipt = serde_json::json!({
            "status": "not_delivered",
            "delivery": request.delivery,
            "operation": request.operation,
            "error": refusal,
        });
        return if refusal == TARGET_CHANGED {
            turn_unavailable(receipt)
        } else {
            receipt
        };
    }
    if let Err((_, msg)) =
        super::session_create_replay::p10_require_dispatched_now(state, guard.as_ref(), operation)
            .await
    {
        return serde_json::json!({
            "status": "not_delivered",
            "delivery": request.delivery,
            "operation": request.operation,
            "error": msg,
        });
    }
    let receipt = if request.delivery == Some(crate::send_delivery::SendDelivery::Interrupt) {
        interrupt_once(state, session, caller, request).await
    } else {
        steer_into_target(state, session, caller, request, operation).await
    };
    if let Some(guard) = guard.as_ref() {
        match receipt["status"].as_str() {
            Some("submitted" | "injected") => {
                super::session_create_replay::p10_settle_status(
                    state,
                    Some(guard),
                    operation,
                    StatusCode::OK,
                    true,
                )
                .await;
            }
            Some("not_delivered") => {
                super::session_create_replay::p10_settle_proven_non_delivery(
                    state,
                    Some(guard),
                    &format!("proven-non-delivery:steer-not-delivered:{operation}"),
                    true,
                )
                .await;
            }
            _ => {
                super::session_create_replay::p10_settle_status(
                    state,
                    Some(guard),
                    operation,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    true,
                )
                .await;
            }
        }
    }
    receipt
}

pub async fn submit(
    state: Arc<AppState>,
    session: String,
    caller: crate::prompt_origin::RequestCaller,
    request: SessionPromptRequest,
) -> Response {
    let Some(operation) = request.operation.as_deref().and_then(operation_key) else {
        return (
            StatusCode::BAD_REQUEST,
            "current_turn requires a stable operation id",
        )
            .into_response();
    };
    let Some(info) = state.hub.session_info(&session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if info.meta.is_orchestrated_child() {
        return (
            StatusCode::CONFLICT,
            "orchestrated child sessions do not accept external prompts",
        )
            .into_response();
    }
    let meta = info.meta;
    let owner = meta
        .owner_user_id
        .clone()
        .unwrap_or_else(|| "system".into());
    let Some(store) = state.store.clone() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if let Err(refusal) = crate::supervisor::p10::check_capability_gate(
        &store,
        &[crate::supervisor::p10::P10_SCOPE_GLOBAL],
        &[crate::supervisor::p10::P10_CAP_DELIVER],
        crate::supervisor::p10::P10_SCOPE_GLOBAL,
        crate::supervisor::p10::P10_CAP_DELIVER,
    )
    .await
    {
        return super::session_create_replay::p10_gate_error(refusal).into_response();
    }
    let Ok(permit) = Arc::clone(&IN_FLIGHT).try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let hash = crate::managed_calls::canonical_digest(&serde_json::json!({
        "caller":&caller, "delivery":request.delivery, "text":request.text,
        "content":request.content, "target":request.target,
        "consume_source":request.consume_source,
    }));
    match store
        .admit_agent_operation(&owner, &session, &operation, &hash)
        .await
    {
        Ok(Admission::Existing(saved)) => {
            if let Some(ref receipt) = saved
                && (receipt["status"] == "submitted" || receipt["status"] == "injected")
                && request.consume_source.is_some()
            {
                settle_message(&state, &session, &row_message(&request), true).await;
            }
            return Json(saved.unwrap_or_else(pending_result)).into_response();
        }
        Ok(Admission::Conflict) => {
            return (StatusCode::CONFLICT, "operation id has different content").into_response();
        }
        Ok(Admission::New) => {}
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
    let pending = serde_json::json!({"status":"pending","delivery":request.delivery,"operation":request.operation});
    let task = tokio::spawn(async move {
        let _permit = permit;
        // The page of a person queues the same message then, and it waits there.
        let refused = state.hub.held_after_restore(&session).then(|| {
            let mut receipt = serde_json::json!({
                "status": "not_delivered",
                "delivery": request.delivery,
                "operation": request.operation,
                "error": holds::RESTORED,
            });
            if caller.is_person() {
                receipt = turn_unavailable(receipt);
            }
            receipt
        });
        if let Some(receipt) = refused {
            let _ = store
                .finish_agent_operation(&owner, &session, &operation, &receipt)
                .await;
            return receipt;
        }
        // An interrupting message is a prompt of its own, taken when it leaves.
        let interrupts = request.delivery == Some(crate::send_delivery::SendDelivery::Interrupt);
        if (request.consume_source.is_some() || !interrupts)
            && let Err(reason) = take_message(
                &state,
                &session,
                &row_message(&request),
                request.consume_source.as_ref(),
                &request.text,
                &request.content,
            )
            .await
        {
            let receipt = serde_json::json!({
                "status": "not_delivered",
                "delivery": request.delivery,
                "operation": request.operation,
                "error": reason,
            });
            let _ = store
                .finish_agent_operation(&owner, &session, &operation, &receipt)
                .await;
            return receipt;
        }
        let mut receipt =
            execute_p10_guarded_steer(&state, &meta, &request, &session, &caller, &operation).await;
        receipt["operation"] = serde_json::json!(request.operation);
        receipt["delivery"] = serde_json::json!(request.delivery);
        receipt["caller"] = serde_json::json!(&caller);
        receipt["origin"] =
            serde_json::json!(crate::prompt_origin::DeliveryOrigin::from_caller(&caller));
        if request.consume_source.is_some() {
            if receipt["status"] == "submitted" || receipt["status"] == "injected" {
                settle_message(&state, &session, &row_message(&request), true).await;
            } else if receipt["status"] == "not_delivered" {
                settle_message(&state, &session, &row_message(&request), false).await;
            }
            // Keep the reservation held on "unknown" so neither timers nor
            // drains can duplicate a steer that may have reached the worker.
        }
        if store
            .finish_agent_operation(&owner, &session, &operation, &receipt)
            .await
            .is_err()
        {
            return result("unknown");
        }
        if receipt["status"] == "submitted" {
            holds::release(
                &state,
                &session,
                request.operation.as_deref().expect("validated operation"),
            )
            .await;
        }
        receipt
    });
    match tokio::time::timeout(Duration::from_millis(500), task).await {
        Ok(Ok(receipt)) => Json(receipt).into_response(),
        Ok(Err(_)) => Json(result("unknown")).into_response(),
        Err(_) => (StatusCode::ACCEPTED, Json(pending)).into_response(),
    }
}

pub async fn receipt(
    State(state): State<Arc<AppState>>,
    Path((session, operation)): Path<(String, String)>,
) -> Response {
    let Some(operation) = operation_key(&operation) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(info) = state.hub.session_info(&session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if info.meta.is_orchestrated_child() {
        return (
            StatusCode::CONFLICT,
            "orchestrated child sessions do not accept external prompts",
        )
            .into_response();
    }
    let owner = info.meta.owner_user_id.unwrap_or_else(|| "system".into());
    let Some(store) = state.store.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store
        .agent_operation_receipt(&owner, &session, &operation)
        .await
    {
        Ok(Some(Some(receipt))) => Json(receipt).into_response(),
        Ok(Some(None)) => Json(pending_result()).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

pub fn try_wrap_up_hint(
    state: &AppState,
    session_id: &str,
    target: Option<&crate::send_delivery::DeliveryTarget>,
) -> bool {
    try_wrap_up_hint_for_follow_up(state, session_id, target, None)
}

pub fn try_wrap_up_hint_for_follow_up(
    state: &AppState,
    session_id: &str,
    target: Option<&crate::send_delivery::DeliveryTarget>,
    follow_up: Option<crate::core::WrapUpFollowUp<'_>>,
) -> bool {
    let Some(target) = target else {
        return false;
    };
    if !state
        .service_config
        .get(&crate::config::schema::PROVIDER_ANTIGRAVITY_WRAP_UP_STEERING)
    {
        return false;
    }
    let provider_key = provider_fence_key_for_session(&state.hub, session_id);
    let plugin_fence = state.plugin_lifecycle_fences.read();
    if provider_key
        .as_ref()
        .and_then(|key| plugin_fence.get(key))
        .and_then(|fence| provider_fence_refusal(*fence))
        .is_some()
    {
        return false;
    }
    state
        .supervisor
        .send_wrap_up_hint_for_follow_up(session_id, target, follow_up)
}

#[derive(Debug, Default, Deserialize)]
pub struct WrapUpQueuedRequest {
    #[serde(default)]
    pub target: Option<crate::send_delivery::DeliveryTarget>,
    #[serde(default)]
    pub editing_token: Option<String>,
}

/// Promote an already-queued Owner-authored row to the front and emit a
/// target-fenced Antigravity wrap-up hint without creating a duplicate prompt
/// or elevating Peer/Automation content.
pub async fn wrap_up_queued(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path((session_id, row_id)): Path<(String, String)>,
    Json(req): Json<WrapUpQueuedRequest>,
) -> Response {
    let caller = authenticated.caller;
    if !caller.is_person() {
        return (
            StatusCode::FORBIDDEN,
            "wrap_up delivery is restricted to the session owner",
        )
            .into_response();
    }
    if state.hub.is_actor_session(&session_id) {
        return client_commands::wrap_up::queued(&state, &caller, &session_id, &row_id, req).await;
    }
    if crate::session_context::pending(&state.hub, &session_id) {
        return (
            StatusCode::CONFLICT,
            "Context changes are pending; send from the Composer or cancel the switch.",
        )
            .into_response();
    }
    let provider_key = provider_fence_key_for_session(&state.hub, &session_id);
    let plugin_fence = state.plugin_lifecycle_fences.read();
    if let Some(refusal) = provider_key
        .as_ref()
        .and_then(|key| plugin_fence.get(key))
        .and_then(|fence| provider_fence_refusal(*fence))
    {
        return (StatusCode::CONFLICT, refusal).into_response();
    }
    let Some(info) = state.hub.session_info(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if info.meta.trashed_at_ms.is_some() {
        return (StatusCode::CONFLICT, session_trash::TRASHED_REFUSAL).into_response();
    }
    if info
        .meta
        .execution_binding
        .as_ref()
        .is_some_and(|binding| binding.managed().is_some())
    {
        return (
            StatusCode::CONFLICT,
            "this child conversation is controlled by its parent's managed call",
        )
            .into_response();
    }
    if let Some(reason) = provider_accounts::controls::parked_reason(&state.accounts, &info.meta) {
        return (StatusCode::CONFLICT, reason).into_response();
    }
    if !session_maintenance::execution_target_connected(&state, &info.meta) {
        return (
            StatusCode::CONFLICT,
            session_maintenance::TARGET_WAIT_REASON,
        )
            .into_response();
    }
    match state
        .hub
        .wrap_up_queued_row(&session_id, &row_id, &caller, req.editing_token.as_deref())
    {
        crate::core::QueuedWrapUpOutcome::SessionNotFound => {
            (StatusCode::NOT_FOUND, "unknown session").into_response()
        }
        crate::core::QueuedWrapUpOutcome::RowNotFound => {
            (StatusCode::NOT_FOUND, "queued message no longer exists").into_response()
        }
        crate::core::QueuedWrapUpOutcome::ForbiddenOrigin => (
            StatusCode::FORBIDDEN,
            "Only your own messages can request wrap-up",
        )
            .into_response(),
        crate::core::QueuedWrapUpOutcome::Reserved => (
            StatusCode::CONFLICT,
            "This message is already being delivered",
        )
            .into_response(),
        crate::core::QueuedWrapUpOutcome::EmptyContent => (
            StatusCode::BAD_REQUEST,
            "empty prompt: no substantive text or content",
        )
            .into_response(),
        crate::core::QueuedWrapUpOutcome::Blocked(reason) => {
            (StatusCode::CONFLICT, reason).into_response()
        }
        crate::core::QueuedWrapUpOutcome::DispatchedImmediately => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "status": "dispatched",
                "delivery": "wrap_up",
                "hinted": false,
            })),
        )
            .into_response(),
        crate::core::QueuedWrapUpOutcome::QueuedFallback => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "status": "queued",
                "delivery": "wrap_up",
                "hinted": false,
            })),
        )
            .into_response(),
        crate::core::QueuedWrapUpOutcome::QueuedFront => {
            let hinted = req.target.as_ref().is_some_and(|target| {
                state
                    .service_config
                    .get(&crate::config::schema::PROVIDER_ANTIGRAVITY_WRAP_UP_STEERING)
                    && state.supervisor.send_wrap_up_hint_for_follow_up(
                        &session_id,
                        target,
                        Some(crate::core::WrapUpFollowUp::RowId(&row_id)),
                    )
            });
            drop(plugin_fence);
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "status": "queued",
                    "delivery": "wrap_up",
                    "hinted": hinted,
                })),
            )
                .into_response()
        }
    }
}

pub async fn options(State(state): State<Arc<AppState>>, Path(session): Path<String>) -> Response {
    state.supervisor.refresh_wrap_up_steering(&session);
    let Some(info) = state.hub.session_info(&session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Capability flags remain useful while idle (e.g. Settings). Only
    // advertise a live target when the session has a current turn.
    let target = (info.meta.status == Status::Busy)
        .then(|| state.supervisor.delivery_target(&session))
        .flatten();
    Json(serde_json::json!({
        "target": target,
        "controls": state.supervisor.delivery_controls(&session),
        "steer": info.meta.supports_current_turn,
        "wrap_up_steering": info.meta.wrap_up_steering,
        "wrap_up_queued_supported": true,
        "wrap_up_draft_supported": true,
        "editing": state.hub.is_editing(&session),
        "editing_id": state.hub.editing_id(&session),
        "editing_token": state.hub.editing_token(&session),
        "status": info.meta.status,
        "paused": info.meta.paused,
        "hold": state.hub.delivery_hold(&session),
        "automatic_prompts": automatic_prompts(&state, &info).await,
        "policy": policy(&state.hub, &session),
    }))
    .into_response()
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::capability_exposure::test_support::Fixture;
    use super::super::peer_notices::tests::{fixture, worker};
    use super::*;
    use crate::remote_runtime::{RemoteBootstrap, RemoteRuntime};
    use crate::runtime_wire::{
        DeliveryControls, DeliveryTarget, Frame, PROTOCOL_VERSION, WorkerSnapshot, read_frame,
        write_frame,
    };
    use serde_json::json;

    pub(in crate::server) async fn connect_workers(
        fixture: &Fixture,
        workers: Vec<WorkerSnapshot>,
    ) -> (Arc<RemoteRuntime>, tokio::net::UnixStream) {
        let (client, mut peer) = tokio::net::UnixStream::pair().unwrap();
        let welcome = async {
            assert!(matches!(
                read_frame(&mut peer).await.unwrap(),
                Some(Frame::Hello { .. })
            ));
            write_frame(
                &mut peer,
                &Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    controller_epoch: 1,
                    workers,
                },
            )
            .await
            .unwrap();
        };
        let (bootstrap, ()) = tokio::join!(
            RemoteBootstrap::from_stream(fixture._root.path().join("broker.sock"), client),
            welcome,
        );
        let bootstrap = bootstrap.unwrap();
        let state = &fixture.state;
        let runtime = RemoteRuntime::new(
            state.hub.clone(),
            &bootstrap,
            "test-generation".into(),
            None,
        );
        state.runtime_router.install("hawk".into(), runtime.clone());
        runtime.start(bootstrap);
        tokio::time::timeout(Duration::from_secs(3), async {
            while !runtime.connected() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        (runtime, peer)
    }

    #[tokio::test]
    async fn steer_refused_at_turn_boundary_has_a_durable_not_delivered_receipt() {
        let fixture = fixture().await;
        let id = "ending-turn";
        // A synthetic provider avoids legacy default-account retirement in
        // this transport test; steering depends on negotiated worker support.
        fixture.add(id, "test-native", false).await;
        let mut snapshot = worker(id, "busy");
        snapshot.current_turn_id = Some("turn-1".into());
        snapshot.supports_current_turn = true;
        snapshot.delivery_controls.version = 1;
        let (runtime, mut peer) = connect_workers(&fixture, vec![snapshot]).await;
        let state = &fixture.state;
        let target = state.supervisor.delivery_target(id).unwrap();
        let request = json!({
            "text": "keep this message",
            "delivery": "current_turn",
            "operation": "boundary-steer",
            "target": target,
        });
        let send = submit(
            state.clone(),
            id.into(),
            crate::prompt_origin::RequestCaller::Person,
            serde_json::from_value(request.clone()).unwrap(),
        );
        let refuse = async {
            let command_id = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let frame = read_frame(&mut peer).await.unwrap().unwrap();
                    if let Frame::CoreCommand {
                        command:
                            crate::runtime_wire::CoreCommand::Steer {
                                command_id,
                                worker_epoch,
                                turn_id,
                                cmid,
                                ..
                            },
                    } = frame
                    {
                        assert_eq!(worker_epoch, target.worker_epoch);
                        assert_eq!(turn_id, target.turn_id);
                        assert_eq!(cmid, "boundary-steer");
                        break command_id;
                    }
                }
            })
            .await
            .unwrap();
            // The Machine checks the real worker at handoff, not the
            // Controller's earlier projection used to pick the target.
            state.hub.set_status(id, Status::Running, None);
            write_frame(
                &mut peer,
                &Frame::CommandAck {
                    session_id: id.into(),
                    command_id,
                    accepted: false,
                    reason: Some("current turn is unavailable".into()),
                    busy: None,
                },
            )
            .await
            .unwrap();
        };
        let (_, ()) = tokio::join!(send, refuse);
        let body = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let response = receipt(
                    State(state.clone()),
                    Path((id.into(), "boundary-steer".into())),
                )
                .await;
                let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024)
                    .await
                    .unwrap();
                let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                if body["status"] != "pending" {
                    break body;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(body["status"], "not_delivered");
        assert_eq!(body["reason"], TURN_UNAVAILABLE);
        // Same operation is observation only, never a second injection.
        let response = submit(
            state.clone(),
            id.into(),
            crate::prompt_origin::RequestCaller::Person,
            serde_json::from_value(request).unwrap(),
        )
        .await;
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            body
        );
        assert!(runtime.pending_for_test().is_empty());
        runtime.disconnect();
    }

    /// Read the next Steer and answer it as the worker does after the adapter.
    async fn answer_steer(peer: &mut tokio::net::UnixStream, id: &str, seq: u64, outcome: &str) {
        let (command_id, cmid, turn_id) = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(Frame::CoreCommand {
                    command:
                        crate::runtime_wire::CoreCommand::Steer {
                            command_id,
                            cmid,
                            turn_id,
                            ..
                        },
                }) = read_frame(peer).await.unwrap()
                {
                    break (command_id, cmid, turn_id);
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(turn_id, "turn-1");
        write_frame(
            peer,
            &Frame::CommandAck {
                session_id: id.into(),
                command_id,
                accepted: true,
                reason: None,
                busy: None,
            },
        )
        .await
        .unwrap();
        write_frame(
            peer,
            &Frame::WorkerEvent {
                agent_no: None,
                diagnostics: Vec::new(),
                session_id: id.into(),
                worker_epoch: "test-epoch".into(),
                runtime_seq: seq,
                event: crate::runtime_wire::RuntimeEvent::Update {
                    update: json!({
                        "sessionUpdate": crate::runtime_wire::STEERING_RESULT_UPDATE,
                        "cmid": cmid,
                        "outcome": outcome,
                    }),
                    cmid: None,
                },
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn steer_waits_for_its_captured_turn_to_open() {
        let fixture = fixture().await;
        let id = "opening-turn";
        fixture.add(id, "test-native", false).await;
        let mut snapshot = worker(id, "busy");
        snapshot.current_turn_id = Some("turn-1".into());
        snapshot.supports_current_turn = true;
        snapshot.delivery_controls.version = 1;
        let (runtime, mut peer) = connect_workers(&fixture, vec![snapshot]).await;
        let state = &fixture.state;
        let request: SessionPromptRequest = serde_json::from_value(json!({
            "text": "one more thing",
            "delivery": "current_turn",
            "operation": "early-steer",
            "target": state.supervisor.delivery_target(id).unwrap(),
        }))
        .unwrap();
        let caller = crate::prompt_origin::RequestCaller::Person;
        // Busy, but the agent has not opened the turn: two proven refusals,
        // then the same message goes in once.
        let (receipt, ()) = tokio::join!(
            steer_into_target(state, id, &caller, &request, "send:early-steer"),
            async {
                answer_steer(&mut peer, id, 1, "not_delivered").await;
                answer_steer(&mut peer, id, 2, "not_delivered").await;
                answer_steer(&mut peer, id, 3, "injected").await;
            }
        );
        assert_eq!(receipt["status"], "injected");
        // An unknown outcome may have reached the agent and is never repeated.
        let (receipt, ()) = tokio::join!(
            steer_into_target(state, id, &caller, &request, "send:early-steer"),
            answer_steer(&mut peer, id, 4, "unknown"),
        );
        assert_eq!(receipt["status"], "unknown");
        assert!(receipt.get("reason").is_none());
        assert!(runtime.pending_for_test().is_empty());
        runtime.disconnect();
    }

    #[tokio::test]
    async fn current_turn_options_keep_idle_capabilities_without_a_live_target() {
        let fixture = super::super::peer_notices::tests::pinned_fixture().await;
        let id = "between-turns";
        fixture.add(id, "claude-code", false).await;
        let mut snapshot = worker(id, "busy");
        snapshot.current_turn_id = Some("turn-ending".into());
        snapshot.supports_current_turn = true;
        snapshot.delivery_controls = DeliveryControls {
            version: 1,
            next_checkpoint: true,
        };
        let (runtime, _peer) = connect_workers(&fixture, vec![snapshot]).await;
        // The worker observation and Hub status can cross at a turn boundary.
        // A capability is not a live turn. Legacy settlement still needs the
        // exact worker observation, even when options no longer offers it.
        fixture.state.hub.set_status(id, Status::Running, None);
        assert!(fixture.state.supervisor.delivery_target(id).is_some());
        let response = options(State(fixture.state.clone()), Path(id.into())).await;
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body["target"].is_null());
        assert_eq!(body["steer"], true);
        assert_eq!(body["controls"]["next_checkpoint"], true);
        assert_eq!(body["controls"]["version"], 1);
        runtime.disconnect();
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_delivery_options_gate_retained_workers() {
        let fixture = super::super::peer_notices::tests::pinned_fixture().await;
        let cases = [
            (1, false, true),
            (2, false, true),
            (0, true, false),
            (1, true, false),
            (2, true, true),
        ];
        let mut workers = Vec::new();
        for provider in ["codex", "antigravity"] {
            for (version, draining, _) in cases {
                let id = format!("{provider}-{version}-{draining}");
                fixture.add(&id, provider, false).await;
                let mut snapshot = worker(&id, "busy");
                snapshot.current_turn_id = Some("turn-1".into());
                snapshot.supports_current_turn = true;
                snapshot.wrap_up_steering = true;
                snapshot.delivery_controls = DeliveryControls {
                    version,
                    next_checkpoint: true,
                };
                snapshot.drain_requested = draining;
                workers.push(snapshot);
            }
        }
        let (runtime, _peer) = connect_workers(&fixture, workers).await;
        let state = &fixture.state;
        for provider in ["codex", "antigravity"] {
            for (version, draining, allowed) in cases {
                let id = format!("{provider}-{version}-{draining}");
                let response = options(State(state.clone()), Path(id.clone())).await;
                assert_eq!(response.status(), StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
                    .await
                    .unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                let target = DeliveryTarget {
                    worker_epoch: "test-epoch".into(),
                    turn_id: "turn-1".into(),
                };
                assert_eq!(
                    body["target"],
                    if allowed {
                        json!(target)
                    } else {
                        serde_json::Value::Null
                    }
                );
                // The fixture's signed Antigravity release supports wrap-up
                // but predates native steering; Codex supports checkpoints.
                assert_eq!(body["steer"], allowed && provider == "codex");
                assert_eq!(
                    body["wrap_up_steering"],
                    allowed && provider == "antigravity"
                );
                assert_eq!(
                    body["controls"],
                    json!({
                        "version": version,
                        "next_checkpoint": allowed && provider == "codex",
                    })
                );
                if !allowed {
                    let caller = crate::prompt_origin::RequestCaller::Person;
                    assert!(
                        begin(
                            state,
                            &id,
                            &caller,
                            "continue",
                            &[],
                            "steer".into(),
                            Some(&target),
                            false
                        )
                        .is_err()
                    );
                    let request = serde_json::from_value(json!({
                        "text": "continue", "operation": "interrupt", "target": target,
                    }))
                    .unwrap();
                    let receipt = interrupt_once(state, &id, &caller, &request).await;
                    assert_eq!(receipt["status"], "not_delivered");
                    assert_eq!(state.hub.delivery_hold(&id), None);
                }
            }
        }
        assert!(runtime.pending_for_test().is_empty());
        runtime.disconnect();
    }

    /// The turn was cancelled and the session went to the Trash meanwhile: the
    /// message is certainly not sent, and its hold must not outlive it.
    #[tokio::test]
    async fn a_replacement_for_a_trashed_session_is_refused_and_releases_its_hold() {
        let fixture = fixture().await;
        let id = "trashed-replacement";
        fixture.add(id, "test-native", false).await;
        let state = &fixture.state;
        state.hub.set_status(id, Status::Running, None);
        let key = format!(
            "{}{id}",
            crate::core::settings_keys::SESSION_DELIVERY_HOLD_PREFIX
        );
        let store = state.store.as_ref().unwrap();
        store.put_setting(&key, &json!("op")).await.unwrap();
        state.hub.publish_delivery_hold(id, Some("op".into()));
        let trash = state
            .hub
            .reserve_trash_items(
                &crate::session_folders::FolderActor::local(),
                &[],
                &[id.into()],
                1,
            )
            .unwrap();
        let caller = crate::prompt_origin::RequestCaller::Person;
        let request: SessionPromptRequest = serde_json::from_value(json!({
            "text": "now", "delivery": "interrupt", "operation": "op",
            "target": {"worker_epoch": "test-epoch", "turn_id": "turn-1"},
        }))
        .unwrap();
        let refused = json!({
            "status": "not_delivered", "error": session_trash::TRASHED_REFUSAL,
        });
        // Before the turn is cancelled, and after it.
        assert_eq!(interrupt_once(state, id, &caller, &request).await, refused);
        assert_eq!(state.hub.delivery_hold(id).as_deref(), Some("op"));
        assert_eq!(
            send_replacement(state, id, "op", &caller, &request).await,
            refused
        );
        assert_eq!(state.hub.delivery_hold(id), None);
        drop(trash);
    }

    #[tokio::test]
    async fn rollout_drain_current_turn_hold_release_still_requires_idle_worker() {
        let fixture = fixture().await;
        let mut workers = Vec::new();
        for (id, cycle) in [("idle", None), ("native-cycle", Some("cycle-1"))] {
            fixture.add(id, "codex", false).await;
            let mut snapshot = worker(id, "draining");
            snapshot.drain_requested = true;
            snapshot.native_cycle_id = cycle.map(str::to_owned);
            snapshot.native_cycle_active = cycle.is_some();
            snapshot.delivery_controls.version = 1;
            workers.push(snapshot);
        }
        let (runtime, _peer) = connect_workers(&fixture, workers).await;
        let state = &fixture.state;
        for (id, status) in [
            ("idle", StatusCode::NO_CONTENT),
            ("native-cycle", StatusCode::CONFLICT),
        ] {
            assert_eq!(state.hub.status(id), Some(Status::Running));
            assert!(state.supervisor.delivery_target(id).is_none());
            assert_eq!(state.supervisor.delivery_controls(id).version, 1);
            let key = format!(
                "{}{id}",
                crate::core::settings_keys::SESSION_DELIVERY_HOLD_PREFIX
            );
            state
                .store
                .as_ref()
                .unwrap()
                .put_setting(&key, &json!("held"))
                .await
                .unwrap();
            state.hub.publish_delivery_hold(id, Some("held".into()));
            let response = release(
                State(state.clone()),
                actor_tests::as_caller(crate::prompt_origin::RequestCaller::Person),
                Path(id.into()),
                Json(ReleaseHold::Message(HeldMessage {
                    operation: "held".into(),
                })),
            )
            .await;
            assert_eq!(response.status(), status);
            assert_eq!(state.hub.delivery_hold(id).is_none(), id == "idle");
        }
        runtime.disconnect();
    }
}
