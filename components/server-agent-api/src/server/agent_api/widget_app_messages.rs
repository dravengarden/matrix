//! Compatibility receipts for confirmations queued by older Cowboy clients.
use super::widget_interactions::{
    admissible, digest, give_to_actor, refusal, require_person_caller, unavailable,
};
use super::*;
use crate::store::session_widgets::order::OrderedWidgetWrite;
use crate::widgets::interactions;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct AppMessageRequest {
    code_sha256: String,
    /// Host-owned id of one confirmation, kept across retries of that send.
    occurrence: String,
    text: String,
    /// The digest of the exact text the person confirmed; required.
    #[serde(default)]
    message_sha256: Option<String>,
    /// An `mcp_app` view's frame lease (docs/widget-apps-mcp.md §6).
    #[serde(default)]
    #[serde(rename = "lease")]
    _lease: Option<String>,
}

fn valid_occurrence(occurrence: &str) -> bool {
    (8..=64).contains(&occurrence.len())
        && occurrence
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Queue a recorded message again only while no stored echo proves its
/// delivery and the store confirms, against the generation this retry was
/// admitted under, that the record belongs to the current transcript. Runs
/// under the widget write order, which Clear also holds from its durable
/// commit to the Hub reset: a message recorded before a Clear keeps its
/// receipt and is never queued again into the new transcript.
async fn requeue_recorded(
    state: &AppState,
    store: &crate::store::Store,
    write: &OrderedWidgetWrite,
    cmid: &str,
    queue: impl AsyncFnOnce() -> bool,
) -> Option<Response> {
    let session_id = write.session_id();
    let Ok(deliverable) = store.widget_prompt_deliverable(write, cmid).await else {
        return Some(unavailable());
    };
    let Ok(echoed) = store.prompt_echoed(session_id, cmid).await else {
        return Some(unavailable());
    };
    let due = !echoed && deliverable && admissible(state, session_id).is_ok();
    // Only an actor can say that it did not store the message.
    (due && !queue().await).then(unavailable)
}

/// `POST /api/sessions/{id}/widgets/{widget_id}/apps/{node_id}/messages`.
pub(in crate::server) async fn api_widget_app_message(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<super::super::AuthenticatedProductRequest>,
    Path((session_id, widget_id, node_id)): Path<(String, String, String)>,
    Json(request): Json<AppMessageRequest>,
) -> Response {
    if let Err(response) = require_person_caller(&authenticated.caller) {
        return response;
    }
    if !valid_occurrence(&request.occurrence) {
        return refusal(StatusCode::BAD_REQUEST, "invalid_occurrence", json!({}));
    }
    let Some(store) = state.store.as_ref() else {
        return unavailable();
    };
    // The text never leaves the device before the person confirms it: there
    // is no preview round-trip, and a send must carry the digest of the text
    // the person saw (docs/widget-apps.md §7).
    let Some(confirmed) = request.message_sha256.as_deref() else {
        return refusal(StatusCode::BAD_REQUEST, "confirmation_required", json!({}));
    };
    if confirmed != digest(&request.text) {
        return refusal(StatusCode::CONFLICT, "changed", json!({}));
    }
    // Admitted now: a Clear after this point refuses the record and every
    // queueing of it.
    let Ok(admission) = store.admit_widget_write(&session_id).await else {
        return unavailable();
    };
    let write = store.order_widget_write(&admission).await;
    let cmid = interactions::app_message_cmid(
        &session_id,
        &widget_id,
        &node_id,
        &request.code_sha256,
        &request.occurrence,
    );
    let queue = async || {
        if state.hub.is_actor_session(&session_id) {
            return give_to_actor(&state, &session_id, request.text.clone(), cmid.clone()).await;
        }
        state.hub.submit(
            &session_id,
            request.text.clone(),
            Vec::new(),
            Some(cmid.clone()),
            &authenticated.caller,
        );
        true
    };
    let sent = || {
        (
            StatusCode::OK,
            Json(json!({"status": "sent", "cmid": cmid, "message": request.text})),
        )
            .into_response()
    };
    // A recorded occurrence answers from its record before any eligibility
    // check: a retry after a lost response must not turn into `closed`,
    // `app_updated` or `session_unavailable` because things moved on since.
    // A recorded message is the Controller's to deliver: it is re-queued
    // here when the session admits prompts, and otherwise stays queued in
    // the Hub or is re-queued by startup recovery.
    match store.widget_interaction(&session_id, &cmid).await {
        Ok(Some(existing)) if existing.message != request.text => {
            return refusal(StatusCode::CONFLICT, "occurrence_reused", json!({}));
        }
        Ok(Some(_)) => {
            if let Some(response) = requeue_recorded(&state, store, &write, &cmid, queue).await {
                return response;
            }
            return sent();
        }
        Ok(None) => {}
        Err(_) => return unavailable(),
    }
    refusal(StatusCode::GONE, "app_retired", json!({}))
}
