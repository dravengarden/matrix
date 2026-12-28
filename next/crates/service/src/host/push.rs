//! Only a signed-in person may register a browser or obtain the sender key.
use crate::http::Caller;
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use session_push::{Push, Request, ServerKey};

/// `choices`: a device can choose which notifications it gets.
pub(super) fn routes(push: Push, choices: bool) -> Router {
    Router::new()
        .route(
            "/v1/push",
            get(key).post(move |push, caller, body| edit(choices, push, caller, body)),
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
    State(push): State<Push>,
    Extension(caller): Extension<Caller>,
    body: axum::body::Bytes,
) -> Result<Response, StatusCode> {
    person(caller)?;
    // Never echo subscription material from decoder or transport errors.
    let request: Request = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !choices && matches!(request, Request::Choose(_) | Request::ReadChoices(_)) {
        return Err(StatusCode::NOT_FOUND);
    }
    tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>(match request {
            Request::ReadChoices(q) => Json(push.choices(&q.endpoint)?).into_response(),
            change => Json(push.edit(change)?).into_response(),
        })
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::CONFLICT)
}

// An edit admitted just before all-browser sign-out must not recreate the
// subscription after revocation. Hold the shared guard until edit completes.
pub(super) fn serialize_edits(routes: Router, auth: signin::SignIn) -> Router {
    use axum::{extract::Request, http::Method, middleware};
    routes.layer(middleware::from_fn(
        move |request: Request, next: middleware::Next| {
            let auth = auth.clone();
            async move {
                if request.method() != Method::POST {
                    return next.run(request).await;
                }
                let Ok(_guard) = auth.browser_registration() else {
                    return StatusCode::CONFLICT.into_response();
                };
                if !matches!(
                    auth.identify(request.method(), request.headers()),
                    Ok(signin::Who::Person { .. })
                ) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                next.run(request).await
            }
        },
    ))
}
