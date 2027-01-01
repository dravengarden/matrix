//! File names for the `@` of a prompt. For the person of the session only.
use super::machine::{Machines, Refusal};
use crate::{
    generated::{Files, FilesAsk},
    http::Caller,
    join::manage::Checkouts,
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use std::sync::Arc;

pub(super) fn routes(service: Checkouts, machines: Arc<Machines>) -> Router {
    Router::new().route(
        "/v1/files",
        post(
            move |caller: Option<Extension<Caller>>, body: Bytes| async move {
                match search(service, machines, caller, &body).await {
                    Ok(files) => {
                        ([(header::CACHE_CONTROL, "no-store")], Json(files)).into_response()
                    }
                    Err((status, reason)) => refused(status, reason),
                }
            },
        ),
    )
}

fn refused(status: StatusCode, reason: &str) -> Response {
    (status, Json(serde_json::json!({"reason":reason}))).into_response()
}

async fn search(
    service: Checkouts,
    machines: Arc<Machines>,
    caller: Option<Extension<Caller>>,
    body: &[u8],
) -> Result<Files, (StatusCode, &'static str)> {
    let forbidden = (StatusCode::FORBIDDEN, "person of this session required");
    let Some(Extension(caller @ Caller::Person { .. })) = caller else {
        return Err(forbidden);
    };
    let ask: FilesAsk = serde_json::from_slice(body)
        .map_err(|_| (StatusCode::UNPROCESSABLE_ENTITY, "invalid file search"))?;
    let session = ask.session.clone();
    let place = tokio::task::spawn_blocking(move || service.files(caller, &session))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(forbidden)?
        .ok_or((
            StatusCode::CONFLICT,
            "File search is not available for this session",
        ))?;
    machines
        .search(place.machine, ask.session, place.root, ask.query)
        .await
        .map(|files| Files { files })
        .map_err(|refusal| match refusal {
            Refusal::Away => (StatusCode::SERVICE_UNAVAILABLE, "The Machine is away"),
            Refusal::Full => (StatusCode::TOO_MANY_REQUESTS, "Too many file searches"),
            Refusal::Slow => (StatusCode::GATEWAY_TIMEOUT, "The Machine did not answer"),
            Refusal::Unavailable | Refusal::Said(_) => (
                StatusCode::BAD_GATEWAY,
                "The Machine cannot search files now",
            ),
        })
}
