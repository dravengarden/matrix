//! Folders and orders of the session list, for the signed-in person only.
use crate::{
    generated::{FolderAsk, Folders},
    http::Caller,
    join::Joined,
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

pub(super) const PATH: &str = "/v1/folders";
/// An order names every row of the list.
pub(super) const LIMIT: usize = 1 << 20;

pub(super) fn routes(service: Joined, offered: bool) -> Router {
    if !offered {
        return Router::new();
    }
    let reads = service.clone();
    Router::new().route(
        PATH,
        get(
            move |caller: Extension<Caller>, headers: HeaderMap| async move {
                let began = crate::http::reads(&headers, "began").then(|| reads.began());
                let mut response = answer(reads, caller, None).await;
                if let Some(began) = began.filter(|_| response.status().is_success()) {
                    response
                        .headers_mut()
                        .insert(crate::http::BEGAN, began.into());
                }
                response
            },
        )
        .post(
            move |caller: Extension<Caller>, body: Bytes| async move {
                match serde_json::from_slice(&body) {
                    Ok(ask) => answer(service, caller, Some(ask)).await,
                    Err(_) => refused(StatusCode::UNPROCESSABLE_ENTITY, "invalid folder change"),
                }
            },
        ),
    )
}

fn refused(status: StatusCode, reason: &str) -> Response {
    (status, Json(serde_json::json!({"reason":reason}))).into_response()
}

async fn answer(
    service: Joined,
    Extension(caller): Extension<Caller>,
    ask: Option<FolderAsk>,
) -> Response {
    if !matches!(caller, Caller::Person { .. }) {
        return refused(StatusCode::FORBIDDEN, "person required");
    }
    let result: Result<anyhow::Result<Folders>, _> =
        tokio::task::spawn_blocking(move || match ask {
            Some(ask) => service.arrange(&caller, &ask),
            None => service.folders(&caller),
        })
        .await;
    match result {
        Ok(Ok(folders)) => ([(header::CACHE_CONTROL, "no-store")], Json(folders)).into_response(),
        Ok(Err(error)) if error.to_string() == "operation conflict" => {
            refused(StatusCode::CONFLICT, "operation conflict")
        }
        // Only this proves that nothing was written.
        Ok(Err(error)) if error.to_string().starts_with("not accepted: ") => refused(
            StatusCode::CONFLICT,
            &error.to_string()["not accepted: ".len()..],
        ),
        _ => refused(StatusCode::SERVICE_UNAVAILABLE, "folders are unavailable"),
    }
}
