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
