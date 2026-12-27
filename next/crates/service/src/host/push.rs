//! Only a signed-in person may register a browser or obtain the sender key.
use crate::http::Caller;
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::get,
};
use session_push::{Push, Request, ServerKey, Stored};

pub(super) fn routes(push: Push) -> Router {
    Router::new()
        .route("/v1/push", get(key).post(edit))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(push)
}

fn person(caller: Caller) -> Result<(), StatusCode> {
    match caller {
        Caller::Person { .. } => Ok(()),
        Caller::AgentSession { .. } => Err(StatusCode::FORBIDDEN),
    }
}

async fn key(
    State(push): State<Push>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<ServerKey>, StatusCode> {
    person(caller)?;
    Ok(Json(push.key()))
}

async fn edit(
    State(push): State<Push>,
    Extension(caller): Extension<Caller>,
    body: axum::body::Bytes,
) -> Result<Json<Stored>, StatusCode> {
    person(caller)?;
    // Never echo subscription material from decoder or transport errors.
    let request: Request = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    tokio::task::spawn_blocking(move || push.edit(request))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map(Json)
        .map_err(|_| StatusCode::CONFLICT)
}
