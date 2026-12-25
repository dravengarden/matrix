//! Session HTTP handlers: creation, info, reload, hibernate, cache protection,
//! prompt submission, bootstrap and question pages.

use super::*;

mod creation_defaults;
mod creation_workspace;
mod delegation_creation;
mod info;
mod prompt_admission;
mod sidebar_detach;
use creation_workspace::creation_workspace;
pub use delegation_creation::SessionDelegationTask;
pub(super) use delegation_creation::choose_for_agent;
use delegation_creation::{agent_creation_inheritance, apply_agent_creation_settings};
pub use info::{SessionInfoQuery, api_session_info};
pub use sidebar_detach::api_session_sidebar_detach;

pub async fn session_reload_target(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
) -> Result<ResolvedProviderGeneration, String> {
    if !state.runtime_router.connected(&meta.machine_id) {
        return Err("session Machine is not connected".to_owned());
    }
    if matches!(meta.status, Status::Busy | Status::Starting)
        || state.hub.session_has_in_flight_prompt(&meta.id)
    {
        return Err(
            "wait for the current turn to finish before loading a new Provider version".to_owned(),
        );
    }
    session_upgrade_target(state, meta).await
}

/// Fail closed if a delegated session's immutable launch profile is not
/// declared by the candidate target Provider package.
pub(crate) fn ensure_delegation_profile_supported(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    target: &ResolvedProviderGeneration,
) -> Result<(), String> {
    let Some(launch) = state.hub.delegation_launch(&meta.id)? else {
        return Ok(());
    };
    let package = state
        .provider_catalog
        .package(&meta.provider, &target.version, &target.digest);
    check_delegation_profile_supported(Some(&launch), package.as_ref())
}

fn check_delegation_profile_supported(
    launch: Option<&crate::runtime_wire::DelegationLaunchSpec>,
    package: Option<&cowboy_provider_sdk::ProviderPackage>,
) -> Result<(), String> {
    let Some(launch) = launch else {
        return Ok(());
    };
    let Some(package) = package else {
        return Err(
            "Provider generation package is unavailable for delegation profile check".into(),
        );
    };
    package
        .manifest
        .runtime
        .delegation_launch_arguments(launch.profile)
        .map(|_| ())
        .map_err(|_| {
            format!(
                "Provider generation has no signed delegation launch profile `{}`",
                launch.profile.as_str()
            )
        })
}

/// The installed release `meta` could adopt: every check of an explicit
/// Reload except that the session is between turns, so a busy session can
/// still be told an update is waiting.
pub async fn session_upgrade_target(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
) -> Result<ResolvedProviderGeneration, String> {
    if !state.runtime_router.connected(&meta.machine_id) {
        return Err("session Machine is not connected".to_owned());
    }
    if !state.hub.provider_version_changeable(&meta.id) {
        return Err("a saved native session is required to load a new Provider version".to_owned());
    }
    if !meta.provider_account_id.is_default() {
        let target = named_upgrade_target(state, meta).await?;
        if meta
            .execution_binding
            .as_ref()
            .is_some_and(|binding| binding.is_colocated())
            && !super::colocated_preparation::supports_generation(
                state,
                &meta.machine_id,
                &target.version,
                &target.digest,
            )
        {
            return Err("Provider generation has no signed direct-native launch profile".into());
        }
        ensure_delegation_profile_supported(state, meta, &target)?;
        return Ok(target);
    }
    let target = installed_upgrade_target(
        state,
        &meta.machine_id,
        &meta.provider,
        &meta.provider_version,
        &meta.provider_generation_digest,
    )
    .await?;
    ensure_delegation_profile_supported(state, meta, &target)?;
    Ok(target)
}

pub async fn api_session_reload_plan(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(info) = state.hub.session_info(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    match session_reload_target(&state, &info.meta).await {
        Ok(target) => Json(serde_json::json!({
            "current_version": info.meta.provider_version,
            "automatic_updates": session_provider_updates::enabled(&state.hub, &session_id),
            "target_version": target.version,
            "target_digest": target.digest,
            "upgrade_available": target.digest != info.meta.provider_generation_digest,
        }))
        .into_response(),
        Err(error) => Json(serde_json::json!({
            "current_version": info.meta.provider_version,
            "automatic_updates": session_provider_updates::enabled(&state.hub, &session_id),
            "upgrade_available": false,
            "blocked_reason": error,
        }))
        .into_response(),
    }
}

pub async fn api_session_reload(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    Query(query): Query<SessionReloadQuery>,
) -> Response {
    let Some(info) = state.hub.session_info(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if info.meta.trashed_at_ms.is_some() {
        return (StatusCode::CONFLICT, session_trash::TRASHED_REFUSAL).into_response();
    }
    if info.meta.require_colocated_admission().is_err() {
        if let Some(refusal) = provider_fence_key_for_session(&state.hub, &session_id)
            .as_ref()
            .and_then(|key| state.plugin_lifecycle_fences.read().get(key).copied())
            .and_then(provider_fence_refusal)
        {
            return (StatusCode::CONFLICT, refusal).into_response();
        }
        return match super::colocated_preparation::retry(&state, &session_id).await {
            Ok(()) if super::colocated_preparation::pending(&state.hub, &session_id).is_some() => {
                (StatusCode::ACCEPTED, "preparing the workspace").into_response()
            }
            Ok(()) => (
                StatusCode::CONFLICT,
                crate::core::SessionMeta::COLOCATED_ADMISSION_UNAVAILABLE,
            )
                .into_response(),
            Err(error) => (StatusCode::CONFLICT, error).into_response(),
        };
    }
    let maintenance = match session_maintenance::reload_lease(&state, &session_id) {
        Ok(lease) => lease,
        Err(error) => return (StatusCode::CONFLICT, error).into_response(),
    };
    if query.upgrade_provider {
        return super::session_create_replay::p10_reload_provider_upgrade(
            &state,
            &info.meta,
            query.expected_generation_digest.as_deref(),
        )
        .await;
    }
    let reload_key = provider_fence_key_for_session(&state.hub, &session_id);
    let fence_refusal = |fences: &HashMap<_, _>| {
        reload_key
            .as_ref()
            .and_then(|key| fences.get(key))
            .and_then(|fence| provider_fence_refusal(*fence))
    };
    let pre_refusal = fence_refusal(&state.plugin_lifecycle_fences.read());
    if let Some(refusal) = pre_refusal {
        return (StatusCode::CONFLICT, refusal).into_response();
    }
    tracing::info!(
        session = %session_id,
        status = ?info.meta.status,
        confirm_active_turn = query.confirm_active_turn,
        "session runtime reload requested"
    );
    if execution::sessions::retry_blocked(&state, &session_id)
        || (info.meta.status != Status::Starting
            && workspace_preparation::resume(&state, &session_id).is_some())
    {
        return (StatusCode::ACCEPTED, "preparing the workspace").into_response();
    }
    let recovery =
        match execution::recovery::before_reload(&state, &session_id, query.confirm_active_turn)
            .await
        {
            Ok(recovery) => recovery,
            Err(error) => return (StatusCode::CONFLICT, error).into_response(),
        };
    let reload_effect = format!("reload:{session_id}:{}", now_ms());
    let p10_reload_guard = match super::session_create_replay::p10_prepare_session_effect(
        &state,
        &info.meta,
        crate::supervisor::p10::P10_CAP_LAUNCH,
        &reload_effect,
        &reload_effect,
    )
    .await
    {
        Ok(guard) => guard,
        Err(refusal) => return refusal.into_response(),
    };
    let pre_refusal = fence_refusal(&state.plugin_lifecycle_fences.read())
        .map(str::to_owned)
        .or_else(|| {
            recovery.is_none().then(|| {
                state
                    .supervisor
                    .check_reload_preflight(&session_id, query.confirm_active_turn)
                    .err()
            })?
        });
    if let Some(refusal) = pre_refusal {
        super::session_create_replay::p10_settle_status(
            &state,
            p10_reload_guard.as_ref(),
            &reload_effect,
            StatusCode::CONFLICT,
            false,
        )
        .await;
        return (StatusCode::CONFLICT, refusal).into_response();
    }
    if let Err(refusal) = super::session_create_replay::p10_require_dispatched_now(
        &state,
        p10_reload_guard.as_ref(),
        &reload_effect,
    )
    .await
    {
        return refusal.into_response();
    }
    // Held from here so a Plugin change cannot begin during the replacement.
    let result: Result<Result<(), String>, &'static str> = {
        let reload_fence = state.plugin_lifecycle_fences.read();
        if let Some(refusal) = fence_refusal(&reload_fence) {
            Err(refusal)
        } else {
            Ok(match recovery {
                Some(intent) => {
                    // Recovery takes this same non-reentrant lease itself.
                    drop(maintenance);
                    state
                        .supervisor
                        .recover_execution_handoff(&session_id, intent)
                }
                None => state
                    .supervisor
                    .reload_session(&session_id, query.confirm_active_turn),
            })
        }
    };
    super::session_create_replay::p10_finish_reload_result(
        &state,
        p10_reload_guard.as_ref(),
        &reload_effect,
        result,
    )
    .await
}

/// Free an idle session's Agent process and Machine slot without ending it.
pub async fn api_session_hibernate(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(session) = state.hub.session_row(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if !state.machine_control.machine_supports(
        &session.machine_id,
        crate::machine_protocol::SESSION_HIBERNATION_PROTOCOL_VERSION,
    ) {
        return (
            StatusCode::CONFLICT,
            "this session's Machine does not support hibernation yet",
        )
            .into_response();
    }
    match state.supervisor.hibernate_session(&session_id) {
        Ok(()) => (StatusCode::ACCEPTED, "hibernating").into_response(),
        Err(error) => (StatusCode::CONFLICT, error).into_response(),
    }
}

fn ensure_positive_u64(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    default: u64,
) {
    let valid = object
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|value| value > 0);
    if !valid {
        object.insert(key.to_owned(), default.into());
    }
}

pub async fn api_session_cache_protection(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(session) = state.hub.session_row(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    let configuration = session.provider_behavior.as_ref().map_or_else(
        || crate::provider::legacy_behavior(&session.provider).configuration,
        |behavior| behavior.configuration.clone(),
    );
    let preferences = state
        .hub
        .config_preferences(&session.id)
        .unwrap_or_else(|| serde_json::json!({}));
    let Some(enabled) = crate::managed_config::cache_protection(&configuration, &preferences)
    else {
        return (
            StatusCode::BAD_REQUEST,
            crate::deepseek_cache::unavailable_message(),
        )
            .into_response();
    };
    let applied = state.supervisor.applied_cache_protection(&session.id);
    // Always verify live gateway snapshot state before reporting `disabled`,
    // because a retained snapshot can outlive an exited or replaced worker.
    match state
        .machine_control
        .adapter_request(
            &session.machine_id,
            "provider-cache-status",
            serde_json::json!({
                "configuration": configuration,
                "sessionId": session.id,
            }),
        )
        .await
    {
        Ok(mut status) => {
            if !enabled
                && status.get("state").and_then(serde_json::Value::as_str) == Some("inactive")
                && let Some(object) = status.as_object_mut()
            {
                object.insert("state".to_owned(), serde_json::json!("disabled"));
            }
            if let Some(object) = status.as_object_mut() {
                object.insert("configuredEnabled".to_owned(), enabled.into());
                object.insert(
                    "optionId".to_owned(),
                    crate::managed_config::CACHE_PROTECTION_ID.into(),
                );
                if let Some(Some(worker_enabled)) = applied {
                    object.insert("appliedEnabled".to_owned(), worker_enabled.into());
                }
                ensure_positive_u64(
                    object,
                    "base_interval_ms",
                    u64::from(crate::deepseek_cache::base_interval_ms()),
                );
                ensure_positive_u64(
                    object,
                    "maximum_attempts",
                    crate::deepseek_cache::MAX_ATTEMPTS,
                );
                ensure_positive_u64(object, "maximum_age_ms", crate::deepseek_cache::MAX_AGE_MS);
                object.insert(
                    "minimumHitTokens".to_owned(),
                    crate::deepseek_cache::minimum_hit_tokens().into(),
                );
                object.insert("contextUsed".to_owned(), session.context_used.into());
            }
            Json(status).into_response()
        }
        Err(error) => {
            tracing::warn!(session = %session.id, machine = %session.machine_id, %error, "Provider cache-protection status unavailable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "cache-protection status is temporarily unavailable",
            )
                .into_response()
        }
    }
}

/// Explicitly disable `DeepSeek` paid keepalive and await confirmed gateway snapshot
/// revocation on the owning Machine before reporting success.
pub async fn api_session_cache_protection_disable(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(session) = state.hub.session_info(&session_id).map(|info| info.meta) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if state.hub.is_managed_child(&session_id) {
        return (StatusCode::CONFLICT, config_revert::MANAGED_CHILD_REFUSAL).into_response();
    }
    let configuration = session.provider_behavior.as_ref().map_or_else(
        || crate::provider::legacy_behavior(&session.provider).configuration,
        |behavior| behavior.configuration.clone(),
    );
    if !crate::deepseek_cache::supported_behavior(&configuration) {
        return (
            StatusCode::BAD_REQUEST,
            crate::deepseek_cache::unavailable_message(),
        )
            .into_response();
    }
    let owner_authorized = matches!(auth.caller, crate::prompt_origin::RequestCaller::Person);
    let id = crate::managed_config::CACHE_PROTECTION_ID;
    let off = serde_json::Value::Bool(false);
    let stored =
        super::actor_settings::store(&state, &session_id, id, &off, owner_authorized).await;
    if let Err(error) = stored.and_then(|replaced| {
        state.supervisor.set_managed_config_option_for_caller(
            &session_id,
            id,
            off,
            owner_authorized,
            replaced.as_ref(),
        )
    }) {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if let Err(error) = state
        .machine_control
        .adapter_request(
            &session.machine_id,
            "provider-cache-revoke",
            serde_json::json!({
                "configuration": configuration,
                "sessionId": session.id,
            }),
        )
        .await
    {
        tracing::warn!(
            session = %session.id,
            machine = %session.machine_id,
            %error,
            "Provider cache-protection revocation failed"
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Gateway keepalive revocation did not complete; retry to confirm paid replay stopped.",
        )
            .into_response();
    }
    api_session_cache_protection(State(state), Path(session_id)).await
}

/// Inject a prompt into a session FROM THE BACKEND (machine-driven). The
/// This bypasses the WS user-input gate precisely because it is the backend,
/// not an interactive client. Works on any session, including `system` ones.
pub async fn api_session_prompt(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(session_id): Path<String>,
    Json(req): Json<SessionPromptRequest>,
) -> Response {
    let caller = authenticated.caller;
    if let Some(rejection) = prompt_admission::reject_prompt_target(&state, &session_id).await {
        return rejection;
    }
    use crate::send_delivery::SendDelivery;
    let delivery = match SendDelivery::resolve(req.delivery, req.force, req.front) {
        Ok(delivery) => delivery,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    if matches!(
        delivery,
        SendDelivery::CurrentTurn | SendDelivery::NextCheckpoint
    ) {
        return send_delivery::submit(state, session_id, caller, req).await;
    }
    if delivery == SendDelivery::Interrupt && req.target.is_some() {
        return send_delivery::submit(state, session_id, caller, req).await;
    }
    if let Some(response) = replayed_submit_response(&state, &session_id, &req, delivery).await {
        let operation = req.operation.as_deref();
        return prompt_admission::after_save(&state, &session_id, operation, response).await;
    }
    let Some(info) = state.hub.session_info(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    // Both go past a pause.
    if (delivery == SendDelivery::Interrupt || req.front)
        && state.hub.needs_person(&session_id, &caller)
    {
        return (StatusCode::CONFLICT, crate::core::PAUSE_NEEDS_A_PERSON).into_response();
    }
    let mut req = req;
    let p10_op = req
        .operation
        .clone()
        .unwrap_or_else(|| format!("api:{}", uuid::Uuid::new_v4()));
    req.operation = Some(p10_op.clone());
    let p10_guard = match super::session_create_replay::p10_prepare_session_effect(
        &state,
        &info.meta,
        crate::supervisor::p10::P10_CAP_DELIVER,
        &p10_op,
        &p10_op,
    )
    .await
    {
        Ok(guard) => guard,
        Err(refusal) => return refusal.into_response(),
    };
    let response = if state.hub.is_actor_session(&session_id) {
        let response = prompt_admission::to_actor(&state, &session_id, &caller, req, delivery);
        let response = response.await;
        if response.status() == StatusCode::SERVICE_UNAVAILABLE {
            // The same operation is given again, so it is not settled yet.
            return response;
        }
        response
    } else {
        dispatch_prompt_under_fence(&state, &session_id, &caller, req, delivery)
    };
    // Keep queued 202 prompts Prepared until actual worker delivery in `dispatch_admitted`.
    // Only settle pre-queue refusals (4xx -> NonDispatch) or unexpected server errors here.
    if response.status() != StatusCode::ACCEPTED {
        super::session_create_replay::p10_settle_status(
            &state,
            p10_guard.as_ref(),
            &p10_op,
            response.status(),
            false,
        )
        .await;
        return response;
    }
    prompt_admission::after_save(&state, &session_id, Some(&p10_op), response).await
}

fn dispatch_prompt_under_fence(
    state: &Arc<AppState>,
    session_id: &str,
    caller: &crate::prompt_origin::RequestCaller,
    req: SessionPromptRequest,
    delivery: crate::send_delivery::SendDelivery,
) -> Response {
    use crate::send_delivery::SendDelivery;
    // Keep the read guard through dispatch. Provider uninstall acquires the
    // write guard before it snapshots active turns, so a prompt can never slip
    // between the fence check and the explicit active-turn confirmation.
    let provider_key = provider_fence_key_for_session(&state.hub, session_id);
    let plugin_prompt_fence = state.plugin_lifecycle_fences.read();
    if let Some(refusal) = provider_key
        .as_ref()
        .and_then(|key| plugin_prompt_fence.get(key))
        .and_then(|fence| provider_fence_refusal(*fence))
    {
        return (StatusCode::CONFLICT, refusal).into_response();
    }
    let built_blocks = match prompt_admission::prompt_blocks(state, session_id, &req) {
        Ok(blocks) => blocks,
        Err(response) => return response,
    };
    if delivery == SendDelivery::WrapUp {
        let response = submit_wrap_up_prompt(state, session_id, caller, req, &built_blocks);
        if response.status() == StatusCode::ACCEPTED {
            super::colocated_preparation::retry_admitted(state, session_id);
        }
        return response;
    }
    // API and UI prompts share one durable queue and cold-admission boundary.
    // Resource pressure must not turn an accepted backend wake into a 404.
    let cmid = Some(
        req.operation
            .unwrap_or_else(|| format!("api:{}", uuid::Uuid::new_v4())),
    );
    if delivery == SendDelivery::Interrupt {
        // Before touching the queue: an interrupt of a retired session only
        // parks, so nothing is queued and nothing cancelled.
        if let Some(refusal) =
            provider_accounts::retirement::session_refusal(&state.accounts, session_id)
        {
            return (StatusCode::CONFLICT, refusal).into_response();
        }
        super::colocated_preparation::retry_admitted(state, session_id);
        let queued = match state.hub.force_submit_admission(
            session_id,
            req.text,
            req.content,
            cmid,
            true,
            caller,
        ) {
            crate::core::PromptAdmission::Accepted { interrupt } => interrupt,
            crate::core::PromptAdmission::Duplicate => {
                return (StatusCode::ACCEPTED, "already accepted").into_response();
            }
            crate::core::PromptAdmission::Rejected => {
                return (StatusCode::CONFLICT, "prompt not admitted").into_response();
            }
        };
        if queued
            && matches!(
                state.hub.status(session_id),
                Some(Status::Busy | Status::Starting)
            )
        {
            if let Err(error) = force_cancel_with_watchdog(state, session_id) {
                return (StatusCode::CONFLICT, error).into_response();
            }
        } else {
            state.hub.drain_now(session_id, caller);
        }
    } else if req.front {
        super::colocated_preparation::retry_admitted(state, session_id);
        if !state
            .hub
            .force_submit_admission(session_id, req.text, req.content, cmid, false, caller)
            .admitted()
        {
            return (StatusCode::CONFLICT, "prompt not admitted").into_response();
        }
    } else {
        super::colocated_preparation::retry_admitted(state, session_id);
        if !state
            .hub
            .submit(session_id, req.text, req.content, cmid, caller)
            .admitted()
        {
            return (StatusCode::CONFLICT, "prompt not admitted").into_response();
        }
    }
    (StatusCode::ACCEPTED, "queued").into_response()
}

async fn replayed_submit_response(
    state: &AppState,
    session_id: &str,
    req: &SessionPromptRequest,
    delivery: crate::send_delivery::SendDelivery,
) -> Option<Response> {
    use crate::send_delivery::SendDelivery;
    if let Some(done) =
        super::client_commands::settle_replayed_submit(state, session_id, req.operation.as_deref())
            .await
    {
        if !done {
            return Some(
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "could not verify prompt delivery state; retry shortly",
                )
                    .into_response(),
            );
        }
        if delivery == SendDelivery::WrapUp {
            return Some(
                (
                    StatusCode::ACCEPTED,
                    Json(serde_json::json!({
                        "delivery": "wrap_up",
                        "status": "duplicate",
                        "hint_emitted": false,
                    })),
                )
                    .into_response(),
            );
        }
        return Some((StatusCode::ACCEPTED, "already accepted").into_response());
    }
    None
}

/// Why no wrap-up is asked for with this new message.
fn wrap_up_refusal(
    caller: &crate::prompt_origin::RequestCaller,
    req: &SessionPromptRequest,
    built_blocks: &[agent_client_protocol::v1::schema::ContentBlock],
) -> Option<(StatusCode, &'static str)> {
    if !caller.is_person() {
        return Some((
            StatusCode::FORBIDDEN,
            "wrap_up delivery is restricted to the session owner",
        ));
    }
    if let Some(op) = req.operation.as_deref()
        && (!crate::wrap_up::is_valid_wrap_up_operation_id(op)
            || !crate::core::Hub::is_authored_cmid(op))
    {
        return Some((StatusCode::BAD_REQUEST, "invalid wrap_up operation id"));
    }
    let json_blocks: Vec<serde_json::Value> = built_blocks
        .iter()
        .map(|b| serde_json::to_value(b).unwrap_or_default())
        .collect();
    (!crate::wrap_up::has_substantive_prompt_blocks(&json_blocks)).then_some((
        StatusCode::BAD_REQUEST,
        "empty prompt: no substantive text or content",
    ))
}

fn submit_wrap_up_prompt(
    state: &AppState,
    session_id: &str,
    caller: &crate::prompt_origin::RequestCaller,
    req: SessionPromptRequest,
    built_blocks: &[agent_client_protocol::v1::schema::ContentBlock],
) -> Response {
    if let Some(refusal) = wrap_up_refusal(caller, &req, built_blocks) {
        return refusal.into_response();
    }
    let cmid = Some(
        req.operation
            .unwrap_or_else(|| format!("api:{}", uuid::Uuid::new_v4())),
    );
    let outcome =
        state
            .hub
            .front_submit_with_outcome(session_id, req.text, req.content, cmid, caller);
    match outcome {
        crate::core::FrontSubmitOutcome::Refused => {
            if state.hub.session_info(session_id).is_none() {
                (StatusCode::NOT_FOUND, "unknown session").into_response()
            } else {
                (
                    StatusCode::CONFLICT,
                    "session unavailable for wrap_up delivery",
                )
                    .into_response()
            }
        }
        crate::core::FrontSubmitOutcome::Duplicate => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "status": "already_accepted",
                "delivery": "wrap_up",
                "hinted": false,
            })),
        )
            .into_response(),
        crate::core::FrontSubmitOutcome::DispatchedImmediately => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "status": "dispatched",
                "delivery": "wrap_up",
                "hinted": false,
            })),
        )
            .into_response(),
        crate::core::FrontSubmitOutcome::QueuedFallback => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "status": "queued",
                "delivery": "wrap_up",
                "hinted": false,
            })),
        )
            .into_response(),
        crate::core::FrontSubmitOutcome::QueuedFront => {
            let hinted = send_delivery::try_wrap_up_hint(state, session_id, req.target.as_ref());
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

/// Internal Agent API creation input. It is deliberately not deserializable
/// from the HTTP request body.
#[derive(Clone, Debug)]
pub struct SessionCreationInheritance {
    pub source_session_id: String,
    pub delegated: bool,
}

fn runtime_inventory(
    machine: &crate::store::MachineRecord,
) -> Vec<crate::machine_protocol::PluginInventory> {
    execution::sessions::providers(machine)
}
pub(super) mod placement;
pub use placement::api_new_session;
pub(super) use placement::placement_preview;

/// Only the internal Agent API router accepts the validated spawn title.
/// Public HTTP creation continues to extract NewSessionRequest directly.
#[derive(serde::Deserialize)]
pub struct AgentCreationBody {
    #[serde(flatten)]
    request: NewSessionRequest,
    title: Option<String>,
}

pub fn place_agent_session(
    hub: &crate::core::Hub,
    creator: &str,
    actor: &crate::session_folders::FolderActor,
    session: &str,
    title: Option<String>,
    beside_creator: bool,
) {
    managed_calls::creator_grants::record_creator(hub, creator, session);
    if let Some(title) = title {
        hub.rename_session(session, title);
    }
    if beside_creator && let Err(error) = hub.place_spawned(creator, session, actor) {
        tracing::warn!(%session, %creator, %error, "spawned session stays where it was created");
    }
    hub.refresh_session_sidebar_meta(session);
}

pub async fn api_new_session_with_inheritance(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    inheritance: Option<Extension<SessionCreationInheritance>>,
    delegation_goal: Option<Extension<crate::runtime_wire::delegation_goal::DelegationGoal>>,
    delegation_task: Option<Extension<SessionDelegationTask>>,
    Json(AgentCreationBody {
        request: mut req,
        title,
    }): Json<AgentCreationBody>,
) -> Response {
    if let Err(code) = placement::prepare_for_write(&state, &authenticated, &mut req).await {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error":{"code":code}})),
        )
            .into_response();
    }
    // Ordinary Agent API creation does not inherit the planner's Tools or
    // MCP policy. Carry its verified creator identity through the same
    // preparation hold so its Codex preferences are initialized first too.
    let inheritance = inheritance.or_else(|| agent_creation_inheritance(&authenticated.caller));
    if delegation_task
        .as_ref()
        .is_some_and(|task| !task.matches(inheritance.as_deref(), &req.provider))
    {
        return (StatusCode::BAD_REQUEST, "invalid_argument").into_response();
    }
    let scoped = match delegation_goal {
        Some(Extension(goal)) => match peer_notices::goal_creation::CreationGoal::new(
            goal,
            &req,
            &authenticated.caller,
            inheritance.as_deref(),
        ) {
            Ok(scoped) => Some(scoped),
            Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
        },
        None => None,
    };
    let placement = inheritance.as_ref().map(|source| SpawnPlacement {
        creator: source.source_session_id.clone(),
        title,
        beside: req.folder_id.is_none(),
    });
    let mut create: std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>> =
        Box::pin(create_new_session(state, authenticated, inheritance, req));
    if let Some(scoped) = scoped {
        create = Box::pin(scoped.scope(create));
    }
    if let Some(Extension(task)) = delegation_task {
        create = Box::pin(task.scope(create));
    }
    if let Some(placement) = placement {
        create = Box::pin(SPAWN_PLACEMENT.scope(placement, create));
    }
    create.await
}

struct SpawnPlacement {
    creator: String,
    title: Option<String>,
    beside: bool,
}

// Like the pinned delegation setting, carry placement across the local and
// split-runtime request types without accepting a parent ID from the body.
tokio::task_local! {
    static SPAWN_PLACEMENT: SpawnPlacement;
}

/// The title that the creating session chose.
pub(super) fn spawn_title() -> Option<String> {
    let title = SPAWN_PLACEMENT.try_with(|spawn| spawn.title.clone());
    title.ok().flatten()
}

pub(super) async fn finalize_creation(
    state: &AppState,
    principal: &ProductPrincipal,
    id: &str,
) -> Result<(), String> {
    session_context::initialized(state, id).await?;
    let _ = SPAWN_PLACEMENT.try_with(|spawn| {
        place_agent_session(
            &state.hub,
            &spawn.creator,
            &folder_actor(state, principal),
            id,
            (!state.hub.is_actor_session(id))
                .then(|| spawn.title.clone())
                .flatten(),
            spawn.beside,
        );
    });
    Ok(())
}

async fn create_new_session(
    state: Arc<AppState>,
    authenticated: AuthenticatedProductRequest,
    inheritance: Option<Extension<SessionCreationInheritance>>,
    mut req: NewSessionRequest,
) -> Response {
    let principal = authenticated.principal.clone();
    if !principal.role.at_least(crate::admin::AdminRole::Operator) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(error) =
        validate_creation_inheritance(&state, &authenticated, inheritance.as_deref())
    {
        return (StatusCode::FORBIDDEN, error).into_response();
    }
    let parent_runtime = creation_defaults::parent_runtime(
        &state.hub,
        &authenticated.caller,
        inheritance.as_deref(),
    );
    let (provider_account_id, runtime) =
        match resolve_new_session_defaults(&state, &principal, &mut req, parent_runtime.as_deref())
            .await
        {
            Ok(resolved) => resolved,
            Err(response) => return response,
        };
    if let Some(refused) =
        agents::creation_refusal(&state, &authenticated, &req.provider, &provider_account_id).await
    {
        return refused;
    }
    if let Some(runtime) = runtime.filter(|runtime| runtime != &req.machine_id) {
        if req.system {
            return (
                StatusCode::BAD_REQUEST,
                "Remote directory sessions cannot be system sessions",
            )
                .into_response();
        }
        let mut request: ExecutionCreateRequest = serde_json::from_value(serde_json::json!({
            "provider": req.provider, "machine_id": req.machine_id, "runtime_machine_id": runtime,
            "cwd": req.cwd.unwrap_or_default(), "origin": req.origin, "initial_prompt": req.initial_prompt,
            "folder_id": req.folder_id, "preset": req.preset,
            "provider_account_id": provider_account_id,
            "context_sources": req.context_sources,
        })).expect("typed creation request");
        request.binding = req.binding;
        request.reserved_id = req.reserved_id;
        request.seed = req.seed;
        request.retained_auth_generation = req.retained_auth_generation;
        return execution::sessions::create(
            State(state),
            Extension(authenticated),
            inheritance,
            Json(request),
        )
        .await;
    }
    if req.machine_id == "local"
        && state
            .provider_catalog
            .latest_package(&req.provider)
            .is_some_and(|(_, _, pkg)| pkg.manifest.runtime.execution_required)
    {
        return (StatusCode::CONFLICT, "execution_target_required").into_response();
    }
    if req.machine_id == "local" && (req.folder_id.is_some() || req.preset.is_some()) {
        return (
            StatusCode::BAD_REQUEST,
            "Directory defaults require an enrolled Machine",
        )
            .into_response();
    }
    if !state
        .supervisor
        .runtime_allowed(&req.provider, &req.machine_id)
    {
        return (
            StatusCode::CONFLICT,
            "Provider policy does not permit this runtime Machine",
        )
            .into_response();
    }
    let cwd = req.cwd.take();
    let session_id = req
        .reserved_id
        .take()
        .unwrap_or_else(|| crate::server::session_create_replay::session_id(&state));
    if web_session_is_missing_machine(&req.machine_id, &req.origin) {
        return (
            StatusCode::CONFLICT,
            "Web session creation requires a connected Machine so its workspace can be isolated",
        )
            .into_response();
    }
    if state
        .plugin_lifecycle_fences
        .read()
        .contains_key(&(req.machine_id.clone(), req.provider.clone()))
    {
        return (
            StatusCode::CONFLICT,
            "Provider is changing on the selected Machine",
        )
            .into_response();
    }
    let p10_guard = match super::session_create_replay::p10_admit_and_dispatch_session_creation(
        &state,
        &principal,
        &req,
        &session_id,
    )
    .await
    {
        Ok(guard) => guard,
        Err(refusal) => return refusal.into_response(),
    };
    let response = if req.machine_id != "local" {
        create_machine_session(
            &state,
            &authenticated,
            req,
            session_id.clone(),
            cwd,
            provider_account_id,
            inheritance.as_deref(),
        )
        .await
    } else {
        create_local_session(
            &state,
            &authenticated,
            req,
            session_id.clone(),
            cwd,
            provider_account_id,
            inheritance.as_deref(),
        )
        .await
    };
    super::session_create_replay::p10_settle_session_creation(
        &state,
        p10_guard.as_ref(),
        &session_id,
        response.status(),
    )
    .await;
    response
}

pub(super) fn validate_creation_inheritance(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    inheritance: Option<&SessionCreationInheritance>,
) -> Result<(), &'static str> {
    if let Some(inheritance) = inheritance {
        if auth.caller != crate::prompt_origin::RequestCaller::agent(&inheritance.source_session_id)
        {
            return Err("permission_denied");
        }
        if inheritance.delegated {
            inheritance_source(state, &auth.principal, inheritance)?;
        }
    }
    Ok(())
}

fn inheritance_source(
    state: &AppState,
    principal: &ProductPrincipal,
    inheritance: &SessionCreationInheritance,
) -> Result<crate::core::SessionMeta, &'static str> {
    state
        .hub
        .session_info(&inheritance.source_session_id)
        .map(|info| info.meta)
        .filter(|source| {
            !source.system
                && !source.closing
                && source.trashed_at_ms.is_none()
                && !state.hub.is_managed_child(&source.id)
                && (!state.product_auth_enabled
                    || source.owner_user_id.as_deref() == Some(principal.user_id.as_str()))
        })
        .ok_or("inheritance_source_unavailable")
}

/// Apply the creation defaults and agent-spawn preferences before admitting
/// a first prompt or scheduling preparation. Only delegation inherits policy.
pub async fn apply_creation_settings(
    state: &AppState,
    principal: &ProductPrincipal,
    session_id: &str,
    folder: Option<&str>,
    configuration: BTreeMap<String, String>,
    inheritance: Option<&SessionCreationInheritance>,
) -> Result<(), String> {
    let defaults =
        folder_defaults::apply_created(state, principal, session_id, folder, configuration).await;
    // A directory error must not leave a child running with the other
    // Provider's Tools defaults.
    if let Some(inheritance) = inheritance
        && let Err(error) =
            apply_agent_creation_settings(state, principal, session_id, inheritance).await
    {
        state
            .hub
            .set_status(session_id, Status::Crashed, Some(error.clone()));
        return Err(error);
    }
    defaults?;
    if !state.hub.is_actor_session(session_id) {
        peer_notices::goal_creation::queue_remote(&state.hub, session_id, inheritance);
    }
    Ok(())
}

use execution::sessions::{CreateRequest as ExecutionCreateRequest, InheritancePreparation};
use provider_accounts::registration::register;
mod resolve_creation;
use resolve_creation::resolve_new_session_defaults;

fn creation_prompt_id(session: &str, prompt: Option<&str>) -> Option<String> {
    prompt
        .filter(|text| !text.trim().is_empty())
        .map(|_| format!("initial:{session}"))
}

/// What the new session runs with, and the generation of its account that is scheduled.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is returned directly by the creation handler"
)]
async fn creation_generation(
    state: &AppState,
    principal: &ProductPrincipal,
    req: &NewSessionRequest,
    machine: &crate::store::MachineRecord,
    account: &crate::provider_account::ProviderAccountId,
) -> Result<(ResolvedProviderGeneration, Option<u64>), Response> {
    let providers = runtime_inventory(machine);
    let mut provider_generation = match provider_accounts::registration::generation(
        &state.accounts,
        &providers,
        &req.provider,
        &principal.user_id,
        account,
        &req.machine_id,
    )
    .await
    {
        Ok(generation) => generation,
        Err(error) => return Err((StatusCode::CONFLICT, error).into_response()),
    };
    if super::colocated_preparation::requires_split(
        state,
        &req.provider,
        &req.machine_id,
        Some((&provider_generation.version, &provider_generation.digest)),
    ) {
        return Err((StatusCode::CONFLICT, "execution_target_required").into_response());
    }
    let scheduling_generation = provider_generation.auth_generation;
    if let Some(retained) = req.retained_auth_generation
        && let Err(error) = provider_accounts::registration::retain_auth_generation(
            &mut provider_generation,
            account,
            retained,
        )
    {
        return Err((StatusCode::CONFLICT, error).into_response());
    }
    Ok((provider_generation, scheduling_generation))
}

/// Registers a session whose Provider runs on an enrolled Machine and
/// schedules its workspace preparation.
pub(super) async fn create_machine_session(
    state: &Arc<AppState>,
    authenticated: &AuthenticatedProductRequest,
    req: NewSessionRequest,
    session_id: String,
    cwd: Option<String>,
    provider_account_id: crate::provider_account::ProviderAccountId,
    inheritance: Option<&SessionCreationInheritance>,
) -> Response {
    let principal = &authenticated.principal;
    if let Some(refused) =
        agents::creation_refusal(state, authenticated, &req.provider, &provider_account_id).await
    {
        return refused;
    }
    if !state
        .project_placement
        .snapshot()
        .allows(&req.machine_id, &req.machine_id)
    {
        return (
            StatusCode::CONFLICT,
            "Machine policy does not permit a local AI session on this project Machine",
        )
            .into_response();
    }
    let (machine, selected_workspace) = match creation_workspace(state, &req, cwd.as_deref()).await
    {
        Ok(workspace) => workspace,
        Err(response) => return response,
    };
    let source_path = selected_workspace.canonical_path.clone();
    let (provider_generation, scheduling_generation) =
        match creation_generation(state, principal, &req, &machine, &provider_account_id).await {
            Ok(generations) => generations,
            Err(response) => return response,
        };

    let configuration = match folder_defaults::admitted_values(state, &req, &provider_generation) {
        Ok(values) => values,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    let registration = match super::colocated_preparation::registration(
        state,
        &req,
        &session_id,
        selected_workspace,
        &provider_account_id,
        &provider_generation,
        principal,
    )
    .await
    {
        Ok(registration) => registration,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    let colocated = registration
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.colocated_pending());
    let preparing = match InheritancePreparation::hold_required(
        state,
        |state| &state.workspace_preparations,
        &session_id,
        inheritance.is_some() || colocated.is_some() || authenticated.caller.is_person(),
    ) {
        Ok(preparing) => preparing,
        Err(error) => return (StatusCode::CONFLICT, error).into_response(),
    };
    let _publication = state.hub.defer_session_publication(&session_id);
    if let Err(error) = agents::policy::reserve(
        state,
        &registration,
        req.binding.as_ref(),
        req.preset.as_deref(),
        inheritance.map(|i| (i.source_session_id.as_str(), i.delegated)),
        agents::CallerKind::of(authenticated),
        Some((principal, req.folder_id.as_deref(), None)),
    )
    .await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if let Err(error) = session_context::initialize_with_prompt(
        state,
        principal,
        &session_id,
        req.context_sources,
        creation_prompt_id(&session_id, req.initial_prompt.as_deref()),
        req.initial_prompt.as_deref(),
    )
    .await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    let birth = match session_births::plan(
        state,
        session_births::New {
            registration: &registration,
            configuration: &configuration,
            inheritance,
            caller: &authenticated.caller,
            prompt: req.initial_prompt.as_deref(),
            message: format!("initial:{session_id}"),
            seed: &req.seed,
        },
    )
    .await
    {
        Ok(birth) => birth,
        Err(error) => return (StatusCode::CONFLICT, error).into_response(),
    };
    if let Err(error) = register(&state.accounts, registration, scheduling_generation).await {
        return (StatusCode::CONFLICT, error).into_response();
    }

    if let Err(error) =
        agents::persist(state, &principal.user_id, &session_id, req.binding.as_ref()).await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if let Err(error) = apply_creation_settings(
        state,
        principal,
        &session_id,
        req.folder_id.as_deref(),
        configuration,
        inheritance,
    )
    .await
    {
        return (StatusCode::BAD_REQUEST, error).into_response();
    }
    let initial_prompt_id = match &birth {
        Some(birth) => birth.message(),
        None => peer_notices::goal_creation::queue_initial(
            &state.hub,
            &session_id,
            req.initial_prompt,
            &authenticated.caller,
            inheritance,
        ),
    };
    if let Err(error) = finalize_creation(state, principal, &session_id).await {
        return (StatusCode::CONFLICT, error).into_response();
    }
    let binding = req.binding.clone();
    let prepare = {
        let (state, session_id) = (Arc::clone(state), session_id.clone());
        move || {
            drop(preparing);
            if let Some(pending) = colocated {
                super::colocated_preparation::schedule(&state, pending);
            } else {
                workspace_preparation::schedule(
                    &state,
                    &session_id,
                    &req.machine_id,
                    &source_path,
                    req.system,
                );
            }
        }
    };
    session_births::finish(birth, prepare).await;
    (
        StatusCode::CREATED,
        Json(NewSessionResponse {
            agent_id: binding.as_ref().map(|b| b.id.clone()),
            agent_revision: binding.as_ref().map(|b| b.revision),
            session_id,
            initial_prompt_id,
            provider_account_id: provider_account_id.clone(),
            provider_version: provider_generation.version,
            provider_generation_digest: provider_generation.digest,
            provider_auth_generation: provider_generation.auth_generation,
        }),
    )
        .into_response()
}

/// Starts a session on the Controller host runtime.
mod local;
pub(super) use local::create_local_session;
mod bootstrap;
pub use bootstrap::api_session_bootstrap;

pub async fn api_question_pages(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    Query(query): Query<QuestionPagesQuery>,
) -> Response {
    if state.hub.session_info(&session_id).is_none() {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    }
    let limit = query.limit.unwrap_or(64).clamp(1, 100);
    let result = match &state.store {
        Some(store) => store
            .question_page_summaries(&session_id, query.before, limit)
            .await
            .map(|(pages, next_before_seq, total)| QuestionPagesResponse {
                total,
                exact: true,
                pages,
                next_before_seq,
            }),
        None => Ok(state
            .hub
            .question_page_summaries(&session_id, query.before, limit)
            .map_or(
                QuestionPagesResponse {
                    total: 0,
                    exact: false,
                    pages: Vec::new(),
                    next_before_seq: None,
                },
                |(pages, next_before_seq, total, exact)| QuestionPagesResponse {
                    total: u64::try_from(total).unwrap_or(u64::MAX),
                    exact,
                    pages,
                    next_before_seq,
                },
            )),
    };
    match result {
        Ok(response) => Json(response).into_response(),
        Err(error) => {
            tracing::warn!(
                session = %session_id,
                error = %error,
                "question page count query failed"
            );
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "question pages unavailable",
            )
                .into_response()
        }
    }
}

pub async fn api_question_page(
    State(state): State<Arc<AppState>>,
    Path((session_id, page_id)): Path<(String, u64)>,
) -> Response {
    if state.hub.session_info(&session_id).is_none() {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    }
    let result = match &state.store {
        Some(store) => store.question_page_at(&session_id, page_id).await,
        None => Ok(state.hub.question_page_at(&session_id, page_id)),
    };
    match result {
        Ok(Some(events)) => (
            // The newest question page can still grow after its root prompt is
            // persisted. A reader may request it while the agent is producing
            // the answer, so treating this route as immutable can pin that
            // partial response on one device for a year. Cursor history remains
            // immutable; explicit question-page reads always revalidate.
            [(header::CACHE_CONTROL, "no-store")],
            Json(HistoryResponse {
                events,
                next_before_seq: None,
                reached_start: false,
            }),
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::warn!(
                session = %session_id,
                page_id,
                %error,
                "question page query failed"
            );
            (StatusCode::SERVICE_UNAVAILABLE, "question page unavailable").into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    include!("session_placement_tests.rs");
    use super::creation_defaults::{CandidateLiveness, select_runtime};
    use super::ensure_positive_u64;
    use crate::project_placement::{
        Configuration, Mode, Policy, RuntimePreferences, RuntimeRestrictions,
    };
    use crate::session_folders::defaults::{DefaultKey, ResolvedDefaults};
    use crate::store::MachineRecord;
    use crate::supervisor::Supervisor;
    use serde_json::json;
    use std::sync::Arc;

    fn supervisor_with_runtime_policy(preferred: &[&str], restricted: &[&str]) -> Supervisor {
        let parse = |bindings: &[&str]| {
            bindings
                .iter()
                .map(|binding| (*binding).to_owned())
                .collect::<Vec<_>>()
        };
        Supervisor::new(
            crate::core::Hub::new(),
            std::path::PathBuf::new(),
            0,
            crate::runtime_router::RuntimeRouter::new(),
        )
        .with_runtime_preferences(Arc::new(
            RuntimePreferences::parse(&parse(preferred)).unwrap(),
        ))
        .with_runtime_restrictions(Arc::new(
            RuntimeRestrictions::parse(&parse(restricted)).unwrap(),
        ))
    }

    fn project_policy(default: Option<&str>) -> Configuration {
        Configuration::bootstrap(default.map(str::to_owned))
    }

    fn runtime_machine(id: &str, provider: &str) -> MachineRecord {
        MachineRecord {
            id: id.into(),
            display_name: id.into(),
            connection_mode: "remote".into(),
            platform: "linux".into(),
            architecture: "x86_64".into(),
            status: "online".into(),
            inventory: json!({"plugins":[{
                "plugin_id":provider,"plugin_version":"1.0.0","generation_digest":"test",
                "contract_fingerprint":"test","state":"active"
            }],"capacity":{"max_sessions":1,"draining":false}}),
            last_seen_at_ms: None,
            revoked: false,
            fingerprint: None,
        }
    }

    #[test]
    fn new_session_inherits_the_authenticated_parent_runtime_before_provider_preferences() {
        use super::creation_defaults::parent_runtime;
        use crate::prompt_origin::RequestCaller;
        let supervisor = supervisor_with_runtime_policy(
            &["codex=ovh", "antigravity=hawk"],
            &["claude-code=ovh", "antigravity=ovh", "antigravity=hawk"],
        );
        let hub = crate::core::Hub::new();
        // A Claude parent on OVH runs against Hawk; a Codex parent on Hawk
        // runs locally. Both callers may create a different Provider.
        super::capability_exposure::test_support::register(&hub, "split", "claude-code", true);
        super::capability_exposure::test_support::register(&hub, "local", "codex", false);
        let defaults = ResolvedDefaults::default();
        let policy = project_policy(None);
        for (provider, top_level) in [
            ("codex", "ovh"),
            ("antigravity", "hawk"),
            ("claude-code", "ovh"),
        ] {
            let req =
                serde_json::from_value(json!({"provider":provider,"machine_id":"hawk"})).unwrap();
            let machines = ["hawk", "ovh"].map(|id| runtime_machine(id, provider));
            for (caller, expected) in [
                (RequestCaller::agent("split"), "ovh"),
                (
                    RequestCaller::agent("local"),
                    if provider == "claude-code" {
                        "ovh"
                    } else {
                        "hawk"
                    },
                ),
                (RequestCaller::Person, top_level),
            ] {
                let parent = parent_runtime(&hub, &caller, None);
                assert_eq!(
                    select_runtime(
                        &req,
                        &defaults,
                        parent.as_deref(),
                        &supervisor,
                        &policy,
                        &machines,
                        &CandidateLiveness {
                            connected: &|_: &str| true,
                            fenced: &|_: &str| false,
                            full: &|_: &MachineRecord| false
                        },
                    )
                    .as_deref(),
                    Some(expected),
                    "{provider}:{caller:?}",
                );
            }
        }
        assert_eq!(
            parent_runtime(
                &hub,
                &RequestCaller::agent("split"),
                Some(&super::SessionCreationInheritance {
                    source_session_id: "split".into(),
                    delegated: true,
                })
            )
            .as_deref(),
            Some("ovh")
        );
    }

    #[test]
    fn new_session_placement_tokens_skip_full_runtimes_within_restrictions() {
        use super::creation_defaults::parent_runtime;
        use crate::prompt_origin::RequestCaller;
        let supervisor = supervisor_with_runtime_policy(
            &[
                "codex=@execution",
                "codex=ovh",
                "claude-code=@execution",
                "claude-code=ovh",
            ],
            &["claude-code=ovh"],
        );
        let hub = crate::core::Hub::new();
        super::capability_exposure::test_support::register(&hub, "split", "claude-code", true);
        let parent = parent_runtime(&hub, &RequestCaller::agent("split"), None);
        assert_eq!(parent.as_deref(), Some("ovh"));
        let defaults = ResolvedDefaults::default();
        let policy = project_policy(None);
        let select = |provider: &str, full: &[&str], explicit: Option<&str>| {
            let mut req: crate::server::NewSessionRequest =
                serde_json::from_value(json!({"provider":provider,"machine_id":"hawk"})).unwrap();
            req.runtime_machine_id = explicit.map(str::to_owned);
            let machines = ["falcon", "hawk", "ovh"].map(|id| runtime_machine(id, provider));
            select_runtime(
                &req,
                &defaults,
                parent.as_deref(),
                &supervisor,
                &policy,
                &machines,
                &CandidateLiveness {
                    connected: &|_: &str| true,
                    fenced: &|_: &str| false,
                    full: &|machine: &MachineRecord| full.contains(&machine.id.as_str()),
                },
            )
        };
        // The Claude parent on OVH no longer pulls a Codex child onto OVH.
        assert_eq!(select("codex", &[], None).as_deref(), Some("hawk"));
        assert_eq!(select("codex", &["hawk"], None).as_deref(), Some("ovh"));
        // All eligible candidates full: the first keeps the choice.
        assert_eq!(
            select("codex", &["hawk", "ovh"], None).as_deref(),
            Some("hawk")
        );
        // An explicit runtime never falls back, even when full.
        assert_eq!(
            select("codex", &["falcon"], Some("falcon")).as_deref(),
            Some("falcon")
        );
        // @execution cannot widen the claude-code=ovh restriction.
        assert_eq!(select("claude-code", &[], None).as_deref(), Some("ovh"));
        assert_eq!(
            select("claude-code", &["ovh"], None).as_deref(),
            Some("ovh")
        );
    }

    #[test]
    fn new_session_wildcard_preference_runs_natively_or_falls_back_to_ovh() {
        use super::creation_defaults::parent_runtime;
        use crate::prompt_origin::RequestCaller;
        let supervisor = supervisor_with_runtime_policy(
            &[
                "*=@execution",
                "*=ovh",
                "antigravity=falcon",
                "antigravity=@execution",
            ],
            &["claude-code=ovh", "antigravity=hawk", "antigravity=falcon"],
        );
        let hub = crate::core::Hub::new();
        super::capability_exposure::test_support::register(&hub, "split", "claude-code", true);
        let parent = parent_runtime(&hub, &RequestCaller::agent("split"), None);
        let defaults = ResolvedDefaults::default();
        let policy = project_policy(None);
        let select = |provider: &str, fenced: &[&str]| {
            let req =
                serde_json::from_value(json!({"provider":provider,"machine_id":"hawk"})).unwrap();
            let machines = ["falcon", "hawk", "ovh"].map(|id| runtime_machine(id, provider));
            select_runtime(
                &req,
                &defaults,
                parent.as_deref(),
                &supervisor,
                &policy,
                &machines,
                &CandidateLiveness {
                    connected: &|_: &str| true,
                    fenced: &|id: &str| fenced.contains(&id),
                    full: &|_: &MachineRecord| false,
                },
            )
        };
        // Native on the project Machine despite the Claude parent on OVH.
        assert_eq!(select("codex", &[]).as_deref(), Some("hawk"));
        // A Provider changing on the project Machine falls back to OVH.
        assert_eq!(select("codex", &["hawk"]).as_deref(), Some("ovh"));
        // claude-code=ovh still wins over the wildcard's @execution.
        assert_eq!(select("claude-code", &[]).as_deref(), Some("ovh"));
        // A Provider's own entries replace the wildcard list.
        assert_eq!(select("antigravity", &[]).as_deref(), Some("falcon"));
        assert_eq!(select("antigravity", &["falcon"]).as_deref(), Some("hawk"));
        // Both fenced: OVH from `*` is not consulted for antigravity.
        assert_eq!(select("antigravity", &["falcon", "hawk"]), None);
    }

    #[test]
    fn new_session_unavailable_parent_falls_back_to_provider_then_service_default() {
        let supervisor = supervisor_with_runtime_policy(&["codex=ovh"], &[]);
        let req = serde_json::from_value(
            json!({"provider":"codex","machine_id":"hawk","folder_id":"folder"}),
        )
        .unwrap();
        let defaults = ResolvedDefaults::default();
        let policy = project_policy(Some("hawk"));
        let mut machines = ["falcon", "ovh"].map(|id| runtime_machine(id, "codex"));
        let select = |machines: &[MachineRecord], ovh_connected| {
            select_runtime(
                &req,
                &defaults,
                Some("falcon"),
                &supervisor,
                &policy,
                machines,
                &CandidateLiveness {
                    connected: &|id: &str| id != "ovh" || ovh_connected,
                    fenced: &|_: &str| false,
                    full: &|_: &MachineRecord| false,
                },
            )
        };
        assert_eq!(select(&machines, true).as_deref(), Some("falcon"));
        machines[0].inventory["capacity"]["draining"] = json!(true);
        assert_eq!(select(&machines, true).as_deref(), Some("ovh"));
        assert_eq!(select(&machines, false).as_deref(), Some("hawk"));
    }

    #[test]
    fn new_session_prefers_ready_codex_runtime_and_skips_unavailable_machines() {
        let supervisor = supervisor_with_runtime_policy(&["codex=ovh"], &[]);
        let req = serde_json::from_value(json!({"provider":"codex","machine_id":"hawk"})).unwrap();
        let defaults = ResolvedDefaults::default();
        let policy = project_policy(None);
        let mut machines = [
            runtime_machine("hawk", "codex"),
            runtime_machine("ovh", "codex"),
        ];
        let select = |machines: &[MachineRecord], ovh_connected| {
            select_runtime(
                &req,
                &defaults,
                None,
                &supervisor,
                &policy,
                machines,
                &CandidateLiveness {
                    connected: &|id: &str| id != "ovh" || ovh_connected,
                    fenced: &|_: &str| false,
                    full: &|_: &MachineRecord| false,
                },
            )
        };
        assert_eq!(select(&machines, true).as_deref(), Some("ovh"));
        // Absence of a selected default leaves the normal local Hawk path.
        assert_eq!(select(&machines, false), None);
        machines[1].inventory["capacity"]["draining"] = json!(true);
        assert_eq!(select(&machines, true), None);
        machines[1].inventory["capacity"]["draining"] = json!(false);
        machines[1].revoked = true;
        assert_eq!(select(&machines, true), None);
        machines[1].revoked = false;
        machines[1].inventory["plugins"][0]["state"] = json!("installing");
        assert_eq!(select(&machines, true), None);
        machines[1].inventory["plugins"] = json!([]);
        assert_eq!(select(&machines, true), None);
        assert_eq!(select(&machines[..1], true), None);
    }

    #[test]
    fn new_session_default_intersects_provider_and_project_policy_in_order() {
        let supervisor = supervisor_with_runtime_policy(
            &["codex=outside", "codex=ovh", "codex=hawk", "codex=falcon"],
            &["codex=ovh", "codex=hawk", "codex=falcon"],
        );
        let req = serde_json::from_value(json!({"provider":"codex","machine_id":"hawk"})).unwrap();
        let defaults = ResolvedDefaults::default();
        let mut policy = project_policy(None);
        policy.machines.insert(
            "ovh".into(),
            Policy {
                agent_mode: Mode::Remote,
                remote_targets: Some(vec!["other".into()]),
                ..Policy::default()
            },
        );
        let machines = ["outside", "ovh", "falcon", "hawk"].map(|id| runtime_machine(id, "codex"));
        assert_eq!(
            select_runtime(
                &req,
                &defaults,
                None,
                &supervisor,
                &policy,
                &machines,
                &CandidateLiveness {
                    connected: &|_: &str| true,
                    fenced: &|_: &str| false,
                    full: &|_: &MachineRecord| false
                },
            )
            .as_deref(),
            Some("hawk")
        );
    }

    #[test]
    fn new_session_defaults_preserve_internally_reserved_local_placement() {
        let supervisor = supervisor_with_runtime_policy(&["codex=ovh"], &[]);
        let mut req: super::NewSessionRequest =
            serde_json::from_value(json!({"provider":"codex","machine_id":"hawk"})).unwrap();
        req.reserved_id = Some("native-fork-destination".into());
        let defaults = ResolvedDefaults::default();
        let policy = project_policy(None);
        let machines = [runtime_machine("ovh", "codex")];
        assert_eq!(
            select_runtime(
                &req,
                &defaults,
                None,
                &supervisor,
                &policy,
                &machines,
                &CandidateLiveness {
                    connected: &|_: &str| true,
                    fenced: &|_: &str| false,
                    full: &|_: &MachineRecord| false
                },
            ),
            None
        );
    }

    #[test]
    fn new_session_prefers_local_antigravity_over_the_service_default() {
        let supervisor =
            supervisor_with_runtime_policy(&["antigravity=hawk"], &["antigravity=hawk"]);
        let mut req: super::NewSessionRequest = serde_json::from_value(json!({
            "provider":"antigravity","machine_id":"hawk","folder_id":"folder"
        }))
        .unwrap();
        let mut defaults = ResolvedDefaults::default();
        let policy = project_policy(Some("ovh"));
        let machines = [runtime_machine("hawk", "antigravity")];
        let select = |req: &super::NewSessionRequest, defaults: &ResolvedDefaults| {
            select_runtime(
                req,
                defaults,
                Some("hawk"),
                &supervisor,
                &policy,
                &machines,
                &CandidateLiveness {
                    connected: &|_: &str| true,
                    fenced: &|_: &str| false,
                    full: &|_: &MachineRecord| false,
                },
            )
        };
        assert_eq!(select(&req, &defaults).as_deref(), Some("hawk"));
        defaults
            .values
            .insert(DefaultKey::RuntimeMachine, Some("ovh".into()));
        assert_eq!(select(&req, &defaults).as_deref(), Some("ovh"));
        // A request's explicit selection takes precedence over either default.
        req.runtime_machine_id = Some("falcon".into());
        assert_eq!(select(&req, &defaults).as_deref(), Some("falcon"));
        req.runtime_machine_id = None;
        // An explicit null folder field stops inheritance; keep its previous
        // Service-default fallback rather than inserting a Provider preference.
        defaults.values.insert(DefaultKey::RuntimeMachine, None);
        assert_eq!(select(&req, &defaults).as_deref(), Some("ovh"));
        defaults.values.clear();
        req.system = true;
        assert_eq!(select(&req, &defaults).as_deref(), Some("ovh"));
        req.system = false;
        req.machine_id = "local".into();
        assert_eq!(select(&req, &defaults).as_deref(), Some("ovh"));
    }

    #[test]
    fn new_session_uses_the_single_allowed_runtime_without_widening_admission() {
        for preferred in [&[][..], &["claude-code=hawk"][..]] {
            let supervisor = supervisor_with_runtime_policy(preferred, &["claude-code=ovh"]);
            let mut req: super::NewSessionRequest =
                serde_json::from_value(json!({"provider":"claude-code","machine_id":"hawk"}))
                    .unwrap();
            let defaults = ResolvedDefaults::default();
            let mut policy = project_policy(None);
            let machines = [runtime_machine("hawk", "claude-code")];
            // The sole permitted runtime is selected even when absent or
            // disconnected; ordinary creation then reports its refusal.
            assert_eq!(
                select_runtime(
                    &req,
                    &defaults,
                    None,
                    &supervisor,
                    &policy,
                    &machines,
                    &CandidateLiveness {
                        connected: &|_: &str| true,
                        fenced: &|_: &str| false,
                        full: &|_: &MachineRecord| false
                    },
                )
                .as_deref(),
                Some("ovh")
            );
            req.runtime_machine_id = Some("hawk".into());
            assert_eq!(
                select_runtime(
                    &req,
                    &defaults,
                    None,
                    &supervisor,
                    &policy,
                    &machines,
                    &CandidateLiveness {
                        connected: &|_: &str| true,
                        fenced: &|_: &str| false,
                        full: &|_: &MachineRecord| false
                    },
                )
                .as_deref(),
                Some("hawk")
            );
            assert!(!supervisor.runtime_allowed(&req.provider, "hawk"));
            req.runtime_machine_id = None;
            policy.machines.insert(
                "ovh".into(),
                Policy {
                    agent_mode: Mode::Disabled,
                    ..Policy::default()
                },
            );
            assert_eq!(
                select_runtime(
                    &req,
                    &defaults,
                    None,
                    &supervisor,
                    &policy,
                    &machines,
                    &CandidateLiveness {
                        connected: &|_: &str| true,
                        fenced: &|_: &str| false,
                        full: &|_: &MachineRecord| false
                    },
                ),
                None
            );
        }
    }

    #[test]
    fn select_runtime_skips_colocated_ovh_for_matrix_pi_gemini() {
        for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
            let preferred = [format!("{provider}=ovh"), format!("{provider}=hawk")];
            let preferred_refs: Vec<&str> = preferred.iter().map(String::as_str).collect();
            let supervisor = supervisor_with_runtime_policy(&preferred_refs, &preferred_refs);
            let defaults = ResolvedDefaults::default();
            let policy = project_policy(None);
            let machines = [
                runtime_machine("ovh", provider),
                runtime_machine("hawk", provider),
            ];
            let live = CandidateLiveness {
                connected: &|_: &str| true,
                fenced: &|_: &str| false,
                full: &|_: &MachineRecord| false,
            };
            let ovh_target: super::NewSessionRequest =
                serde_json::from_value(json!({"provider": provider, "machine_id": "ovh"})).unwrap();
            assert_eq!(
                select_runtime(
                    &ovh_target,
                    &defaults,
                    Some("ovh"),
                    &supervisor,
                    &policy,
                    &machines,
                    &live,
                )
                .as_deref(),
                Some("hawk")
            );
            let hawk_target: super::NewSessionRequest =
                serde_json::from_value(json!({"provider": provider, "machine_id": "hawk"}))
                    .unwrap();
            assert_eq!(
                select_runtime(
                    &hawk_target,
                    &defaults,
                    Some("ovh"),
                    &supervisor,
                    &policy,
                    &machines,
                    &live,
                )
                .as_deref(),
                Some("ovh")
            );
        }
    }

    #[test]
    fn ensure_positive_u64_preserves_positive_numbers_and_replaces_invalid_values() {
        let mut obj = serde_json::Map::new();
        obj.insert("valid".to_owned(), serde_json::json!(42));
        obj.insert("zero".to_owned(), serde_json::json!(0));
        obj.insert("null_val".to_owned(), serde_json::Value::Null);
        obj.insert("str_val".to_owned(), serde_json::json!("100"));

        ensure_positive_u64(&mut obj, "valid", 99);
        ensure_positive_u64(&mut obj, "zero", 99);
        ensure_positive_u64(&mut obj, "null_val", 99);
        ensure_positive_u64(&mut obj, "str_val", 99);
        ensure_positive_u64(&mut obj, "missing", 99);

        assert_eq!(obj["valid"], serde_json::json!(42));
        assert_eq!(obj["zero"], serde_json::json!(99));
        assert_eq!(obj["null_val"], serde_json::json!(99));
        assert_eq!(obj["str_val"], serde_json::json!(99));
        assert_eq!(obj["missing"], serde_json::json!(99));
    }

    #[test]
    fn delegation_profile_upgrade_check_fails_closed_when_profile_or_package_missing() {
        let launch = crate::runtime_wire::DelegationLaunchSpec {
            profile: cowboy_provider_sdk::DelegationRuntimeProfile::ExecutorV1,
            codex: Some(cowboy_provider_sdk::CodexDelegationConfig::default()),
        };
        assert!(super::check_delegation_profile_supported(None, None).is_ok());

        let missing_err =
            super::check_delegation_profile_supported(Some(&launch), None).unwrap_err();
        assert!(missing_err.contains("unavailable"), "got {missing_err}");

        let mut source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../../plugins/codex/provider.json"))
                .expect("valid codex provider source");
        let with_profile =
            cowboy_provider_sdk::build_package(source.clone().compile().unwrap()).unwrap();
        assert!(
            super::check_delegation_profile_supported(Some(&launch), Some(&with_profile)).is_ok()
        );

        source.runtime.delegation_profiles.clear();
        let without_profile =
            cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let profile_err =
            super::check_delegation_profile_supported(Some(&launch), Some(&without_profile))
                .unwrap_err();
        assert!(
            profile_err.contains("executor_v1"),
            "expected executor_v1 in error, got {profile_err}"
        );
    }
}

#[cfg(test)]
mod residency_prompt_tests {
    use super::*;

    #[tokio::test]
    async fn http_prompt_admission_refusal_is_not_an_accepted_receipt() {
        let fixture = crate::server::peer_notices::tests::document_fixture().await;
        let state = fixture.state.clone();
        let id = "http-prompt-trash";
        let owner = fixture.add(id, "codex", false).await.owner_user_id.unwrap();
        state.hub.set_status(id, Status::Exited, None);
        let auth = || AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: owner.clone(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let reservation = state
            .hub
            .reserve_trash_items(
                &crate::session_folders::FolderActor::local(),
                &[],
                &[id.into()],
                1,
            )
            .unwrap();
        for (front, force) in [(false, false), (true, false), (false, true)] {
            let request: SessionPromptRequest = serde_json::from_value(serde_json::json!({"text":"keep","operation":"http-race","front":front,"force":force})).unwrap();
            let response = api_session_prompt(
                State(state.clone()),
                Extension(auth()),
                Path(id.into()),
                Json(request),
            )
            .await;
            assert_eq!(response.status(), StatusCode::CONFLICT);
        }
        assert!(
            state
                .hub
                .queue_and_drafts(id, |_| true)
                .unwrap()
                .0
                .is_empty()
        );
        drop(reservation);
    }
}
