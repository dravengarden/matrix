//! Only a signed-in person may register a browser or obtain the sender key.
use crate::http::Caller;
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use session_push::{Push, Request, ServerKey};

/// `choices`: a device can choose which notifications it gets.
pub(super) fn routes(push: Push, choices: bool, auth: signin::SignIn) -> Router {
    Router::new()
        .route(
            "/v1/push",
            get(key).post(move |push, caller, headers, body| {
                edit(choices, auth, push, caller, headers, body)
            }),
        )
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
    choices: bool,
    auth: signin::SignIn,
    State(push): State<Push>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, StatusCode> {
    person(caller)?;
    let slot = auth.reserve_push(&headers)?;
    // Never echo subscription material from decoder or transport errors.
    let request: Request = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !choices && matches!(request, Request::Choose(_) | Request::ReadChoices(_)) {
        return Err(StatusCode::NOT_FOUND);
    }
    // Dropping the HTTP request cannot cancel a blocking write. Acquire
    // the shared lock and recheck the cookie in the task that actually writes.
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        with_registration(&auth, &headers, || {
            match request {
                Request::ReadChoices(q) => push
                    .choices(&q.endpoint)
                    .map(|value| Json(value).into_response()),
                change => push.edit(change).map(|value| Json(value).into_response()),
            }
            .map_err(|_| StatusCode::CONFLICT)
        })
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

fn with_registration<T>(
    auth: &signin::SignIn,
    headers: &HeaderMap,
    write: impl FnOnce() -> Result<T, StatusCode>,
) -> Result<T, StatusCode> {
    let _guard = auth
        .browser_registration()
        .map_err(|_| StatusCode::CONFLICT)?;
    if !matches!(
        auth.identify(&Method::POST, headers),
        Ok(signin::Who::Person { .. })
    ) {
        return Err(StatusCode::FORBIDDEN);
    }
    write()
}

#[cfg(test)]
mod tests;
