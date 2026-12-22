//! The owner's REST routes under `/api/sessions/{id}/swarm`. They are
//! authorized by `http_policy::authorize_session_route`. Member routes take
//! the immutable member ID, never a name.
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    MemberAction, PostMessageRequest, ReadBoardRequest, Result, SwarmError, change_member,
    close_swarm, swarm_post, swarm_read, swarm_status,
};
use crate::server::AppState;

type App = State<Arc<AppState>>;

/// The owner acts through the coordinator, so a worker has no such routes.
fn coordinator(state: &AppState, session_id: &str) -> Result<()> {
    if state.hub.is_orchestrated_child(session_id) {
        return Err(SwarmError::new(
            "permission_denied",
            "swarm REST endpoints are only valid on coordinator root sessions",
        ));
    }
    Ok(())
}

fn respond(result: Result<impl Serialize>) -> Response {
    let error = match result {
        Ok(value) => return Json(value).into_response(),
        Err(error) => error,
    };
    let status = match error.code {
        "session_not_found" | "swarm_not_found" | "member_not_found" => StatusCode::NOT_FOUND,
        "permission_denied" => StatusCode::FORBIDDEN,
        "invalid_argument" | "invalid_channel" | "invalid_name" | "invalid_model" => {
            StatusCode::BAD_REQUEST
        }
        "swarm_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::CONFLICT,
    };
    let body = json!({"error": {"code": error.code, "message": error.message}});
    (status, Json(body)).into_response()
}

async fn status(State(state): App, Path(session): Path<String>) -> Response {
    let result = async {
        coordinator(&state, &session)?;
        swarm_status(&state, &session).await
    };
    respond(result.await)
}

#[derive(Deserialize)]
struct MessagesQuery {
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    since: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    tail: bool,
}

/// Without `since`, the newest messages in order. Never moves a cursor.
async fn messages(
    State(state): App,
    Path(session): Path<String>,
    Query(query): Query<MessagesQuery>,
) -> Response {
    let read = ReadBoardRequest {
        tail: query.tail || query.since.is_none(),
        channel: query.channel,
        since: query.since,
        limit: query.limit,
        peek: true,
    };
    let result = async {
        coordinator(&state, &session)?;
        swarm_read(&state, &session, None, read).await
    };
    respond(result.await)
}

async fn post_message(
    State(state): App,
    Path(session): Path<String>,
    Json(request): Json<PostMessageRequest>,
) -> Response {
    let result = async {
        coordinator(&state, &session)?;
        swarm_post(&state, &session, None, true, request).await
    };
    respond(result.await)
}

async fn member(
    State(state): App,
    Path((session, member, action)): Path<(String, String, String)>,
) -> Response {
    let action = match action.as_str() {
        "stop" => MemberAction::Hold,
        "resume" => MemberAction::Resume,
        "kill" => MemberAction::Kill,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let result = async {
        coordinator(&state, &session)?;
        change_member(&state, &session, None, &member, action).await
    };
    respond(result.await)
}

async fn close(State(state): App, Path(session): Path<String>) -> Response {
    let result: Result<Value> = async {
        coordinator(&state, &session)?;
        close_swarm(&state, &session, None).await
    }
    .await;
    respond(result)
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/sessions/{id}/swarm", get(status))
        .route(
            "/api/sessions/{id}/swarm/messages",
            get(messages).post(post_message),
        )
        .route(
            "/api/sessions/{id}/swarm/members/{member_id}/{action}",
            post(member),
        )
        .route("/api/sessions/{id}/swarm/close", post(close))
}
