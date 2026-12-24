use super::*;

pub(super) async fn reject_prompt_target(state: &AppState, session_id: &str) -> Option<Response> {
    if state.hub.is_orchestrated_child(session_id) {
        return Some(
            (
                StatusCode::CONFLICT,
                "orchestrated child sessions reject external prompts",
            )
                .into_response(),
        );
    }
    if crate::session_context::pending(&state.hub, session_id) {
        return Some(
            (
                StatusCode::CONFLICT,
                "Context changes are pending; use sessions.context_send with its revision",
            )
                .into_response(),
        );
    }
    if let Err(error) = state
        .hub
        .ensure_resident(session_id, "session_prompt")
        .await
    {
        tracing::warn!(%error, "prompt hydration failed");
        return Some(
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "session history temporarily unavailable",
            )
                .into_response(),
        );
    }
    None
}

/// How long an accepted prompt may wait for its Store commit before the caller
/// is told the outcome is unknown. A healthy commit takes milliseconds.
const PROMPT_SAVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Answer an accepted prompt only once the Store holds it, so the answer stays
/// true if the Controller stops right after. An unconfirmed save is no refusal:
/// the prompt may still run, and its operation id makes a retry safe.
pub(super) async fn after_save(
    state: &AppState,
    session_id: &str,
    operation: Option<&str>,
    response: Response,
) -> Response {
    if response.status() != StatusCode::ACCEPTED
        || state
            .hub
            .pending_saved(session_id, PROMPT_SAVE_TIMEOUT)
            .await
    {
        return response;
    }
    tracing::error!(session = %session_id, "accepted prompt is not confirmed in the Store");
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({"error": {
            "code": "prompt_save_unconfirmed",
            "message": "the prompt was accepted but its save is not confirmed; it may still run. Retry with the same operation id.",
            "operation": operation,
        }})),
    )
        .into_response()
}

/// The content of a prompt for this session, or why it takes none.
#[allow(clippy::result_large_err)]
pub(super) fn prompt_blocks(
    state: &AppState,
    session_id: &str,
    req: &SessionPromptRequest,
) -> Result<Vec<agent_client_protocol::v1::schema::ContentBlock>, Response> {
    let Some(info) = state.hub.session_info(session_id) else {
        return Err((StatusCode::NOT_FOUND, "unknown session").into_response());
    };
    if info.meta.trashed_at_ms.is_some() {
        return Err((StatusCode::CONFLICT, session_trash::TRASHED_REFUSAL).into_response());
    }
    if info
        .meta
        .execution_binding
        .as_ref()
        .is_some_and(|binding| binding.managed().is_some())
    {
        return Err((
            StatusCode::CONFLICT,
            "this child conversation is controlled by its parent's managed call",
        )
            .into_response());
    }
    if req
        .operation
        .as_deref()
        .is_some_and(crate::agent_model::is_reserved_call_notice_cmid)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "reserved completion notice message id is not allowed",
        )
            .into_response());
    }
    build_prompt_blocks(&req.text, &req.content).ok_or_else(|| {
        (StatusCode::BAD_REQUEST, "empty prompt: no text or content").into_response()
    })
}

/// Give the prompt to the actor that has the queue of this session.
pub(super) async fn to_actor(
    state: &Arc<AppState>,
    session_id: &str,
    caller: &crate::prompt_origin::RequestCaller,
    req: SessionPromptRequest,
    delivery: crate::send_delivery::SendDelivery,
) -> Response {
    use crate::send_delivery::SendDelivery;
    use client_commands::actor::{Admission, Place, submit};
    let blocks = match prompt_blocks(state, session_id, &req) {
        Ok(blocks) => blocks,
        Err(response) => return response,
    };
    let place = match delivery {
        SendDelivery::WrapUp => {
            if let Some(refusal) = super::wrap_up_refusal(caller, &req, &blocks) {
                return refusal.into_response();
            }
            let new = || format!("api:{}", uuid::Uuid::new_v4());
            let cmid = req.operation.unwrap_or_else(new);
            let (text, target) = ((req.text, req.content), req.target.as_ref());
            let wrap_up = client_commands::wrap_up::new_message;
            return wrap_up(state, caller, session_id, text, cmid, target)
                .await
                .into_response();
        }
        SendDelivery::Interrupt => {
            let retired =
                provider_accounts::retirement::session_refusal(&state.accounts, session_id);
            if let Some(refusal) = retired {
                return (StatusCode::CONFLICT, refusal).into_response();
            }
            Place::Now
        }
        _ if req.front => Place::First,
        _ => Place::Back,
    };
    crate::server::colocated_preparation::retry_admitted(state, session_id);
    let text = (req.text, req.content);
    match submit(state, caller, session_id, text, req.operation, place).await {
        Admission::Accepted => (StatusCode::ACCEPTED, "queued").into_response(),
        Admission::Repeated => (StatusCode::ACCEPTED, "already accepted").into_response(),
        Admission::Refused(reason) => (StatusCode::CONFLICT, reason).into_response(),
        Admission::NotStored => {
            (StatusCode::SERVICE_UNAVAILABLE, actor_commands::NOT_STORED).into_response()
        }
        Admission::Unknown => {
            (StatusCode::SERVICE_UNAVAILABLE, actor_commands::UNKNOWN).into_response()
        }
    }
}
