//! Only a signed-in person may register a browser or obtain the sender key.
use crate::http::Caller;
use axum::{
    Extension, Json, Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, Request as HttpRequest, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use session_push::{Push, Request, ServerKey};

pub(super) fn scope(signin: &signin::Config, service: &str) -> anyhow::Result<String> {
    // Push::open clears devices on a scope change. Preserve the original v4
    // tuple for this installation across sign-in upgrades and rollbacks.
    let legacy;
    let issuer = match signin.registration {
        signin::Registration::V4 { .. } => &signin.issuer,
        signin::Registration::V1 { .. } => {
            let origin = signin
                .issuer
                .strip_suffix("/oidc/v1")
                .ok_or_else(|| anyhow::anyhow!("invalid v1 issuer"))?;
            legacy = format!("{origin}/oauth2/v4");
            &legacy
        }
    };
    Ok(serde_json::to_string(&(issuer, &signin.owner, service))?)
}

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

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Presence {
    device_id: String,
    session_id: Option<String>,
}

pub(super) fn presence(push: Push, service: crate::join::Joined, owner: String) -> Router {
    Router::new()
        .route(
            "/v1/push/presence",
            axum::routing::post(
                move |Extension(caller): Extension<Caller>, Json(body): Json<Presence>| async move {
                    if !matches!(&caller, Caller::Person { subject } if *subject == owner) {
                        return StatusCode::FORBIDDEN;
                    }
                    tokio::task::spawn_blocking(move || {
                        if body
                            .session_id
                            .as_ref()
                            .is_some_and(|s| !service.owns_session(caller, s))
                            || push.presence(body.device_id, body.session_id).is_err()
                        {
                            return StatusCode::BAD_REQUEST;
                        }
                        StatusCode::NO_CONTENT
                    })
                    .await
                    .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
                },
            ),
        )
        .layer(DefaultBodyLimit::max(4096))
}

/// A sign-out can name the push address of its browser. The page cannot remove
/// it afterwards, and it must not wait for a browser that never tells it.
pub(super) fn forget_on_sign_out(push: Push, auth: signin::SignIn, router: Router) -> Router {
    router.layer(middleware::from_fn(
        move |request: HttpRequest, next: Next| {
            let (push, auth) = (push.clone(), auth.clone());
            async move {
                if request.method() != Method::POST || request.uri().path() != signin::SIGN_OUT {
                    return next.run(request).await;
                }
                let (parts, body) = request.into_parts();
                let named = to_bytes(body, 4096)
                    .await
                    .ok()
                    .and_then(|body| serde_json::from_slice(&body).ok())
                    .filter(|named| matches!(named, Request::Remove(_)));
                // Only the person whose sign-in ends here speaks for the device.
                let named = named.filter(|_| {
                    matches!(
                        auth.identify(&Method::POST, &parts.headers),
                        Ok(signin::Who::Person { .. })
                    )
                });
                let response = next
                    .run(HttpRequest::from_parts(parts, Body::empty()))
                    .await;
                if let Some(named) = named
                    && response.status().is_success()
                {
                    // A failed write never brings the sign-in back. The page drops
                    // the address in its browser as well.
                    let _ = tokio::task::spawn_blocking(move || push.edit(named)).await;
                }
                response
            }
        },
    ))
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
