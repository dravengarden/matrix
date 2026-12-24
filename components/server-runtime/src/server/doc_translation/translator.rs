//! Forwards a reader's documents to the service that the selected
//! `document_translator` Plugin describes, and streams its results back.
//!
//! The Controller is the only client the service knows. It names the signed-in
//! user on every request, and the browser learns neither the service's address
//! nor how the Controller proves itself.

use super::load_preferences;
use crate::server::{AppState, AuthenticatedProductRequest};
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use futures::StreamExt as _;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

mod connection;
use connection::Connection;

/// The service accepts 4 MiB of source; JSON escapes can double it.
const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024 + 64 * 1024;
const MAX_CONTROL_BYTES: usize = 64 * 1024;
/// For a whole answer. A stream has to begin within it.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
/// A stream ends after this, and the reader's next one is authorized again.
const STREAM_LIFETIME: Duration = Duration::from_secs(15 * 60);

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/doc-translation/translator", get(status))
        .route(
            "/api/doc-translation/documents",
            post(submit).layer(DefaultBodyLimit::max(MAX_DOCUMENT_BYTES)),
        )
        .route("/api/doc-translation/documents/{id}", delete(leave))
        .route("/api/doc-translation/documents/{id}/events", get(events))
        .route(
            "/api/doc-translation/documents/{id}/focus",
            put(focus).layer(DefaultBodyLimit::max(MAX_CONTROL_BYTES)),
        )
        .route(
            "/api/doc-translation/documents/{id}/retranslate",
            post(retranslate).layer(DefaultBodyLimit::max(MAX_CONTROL_BYTES)),
        )
}

#[derive(Deserialize)]
struct ReaderQuery {
    reader: String,
}

async fn status(State(state): State<Arc<AppState>>) -> Response {
    let plugin = state.plugin_catalog.document_translator();
    let connected = plugin
        .as_ref()
        .is_some_and(|plugin| connection(&state, &plugin.id).is_some());
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"plugin": plugin, "connected": connected})),
    )
        .into_response()
}

async fn submit(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    body: Bytes,
) -> Response {
    let translator = match admit(&state, &auth).await {
        Ok(translator) => translator,
        Err(refusal) => return refusal.into_response(),
    };
    translator
        .forward(Method::POST, "v1/translations", Some(body))
        .await
}

async fn events(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Query(query): Query<ReaderQuery>,
) -> Response {
    let translator = match admit(&state, &auth).await {
        Ok(translator) => translator,
        Err(refusal) => return refusal.into_response(),
    };
    let Some(path) = document_path(&id, "/events", Some(&query.reader)) else {
        return UNKNOWN.into_response();
    };
    translator.stream(&path, state.shutdown.clone()).await
}

async fn focus(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    control(&state, &auth, Method::PUT, &id, "/focus", body).await
}

async fn retranslate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let action = "/retranslate";
    control(&state, &auth, Method::POST, &id, action, body).await
}

async fn control(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    method: Method,
    id: &str,
    action: &str,
    body: Bytes,
) -> Response {
    let translator = match admit(state, auth).await {
        Ok(translator) => translator,
        Err(refusal) => return refusal.into_response(),
    };
    let Some(path) = document_path(id, action, None) else {
        return UNKNOWN.into_response();
    };
    translator.forward(method, &path, Some(body)).await
}

async fn leave(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Query(query): Query<ReaderQuery>,
) -> Response {
    // Leaving works after translation was turned off, or work would go on.
    let Some(translator) = selected(&state, &auth) else {
        return NOT_CONNECTED.into_response();
    };
    let Some(path) = document_path(&id, "", Some(&query.reader)) else {
        return UNKNOWN.into_response();
    };
    translator.forward(Method::DELETE, &path, None).await
}

fn connection(state: &AppState, plugin_id: &str) -> Option<Connection> {
    connection::load(&connection::path(
        state.plugin_catalog.plugin_dir.root(),
        plugin_id,
    ))
}

fn selected(state: &AppState, auth: &AuthenticatedProductRequest) -> Option<Translator> {
    let plugin = state.plugin_catalog.document_translator()?;
    Some(Translator {
        connection: connection(state, &plugin.id)?,
        owner: auth.principal.user_id.clone(),
    })
}

/// Translation is opt-in per user, whatever the browser asks for.
async fn admit(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
) -> Result<Translator, Refusal> {
    let translator = selected(state, auth).ok_or(NOT_CONNECTED)?;
    if load_preferences(state, &translator.owner).await.enabled {
        Ok(translator)
    } else {
        Err(Refusal(StatusCode::FORBIDDEN, "translation_disabled"))
    }
}

/// The path of one translation, or `None` when a part could change it.
pub(super) fn document_path(id: &str, action: &str, reader: Option<&str>) -> Option<String> {
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    if id.len() != 32 || !id.bytes().all(hex) {
        return None;
    }
    let path = format!("v1/translations/{id}{action}");
    match reader {
        None => Some(path),
        Some(reader)
            if (1..=100).contains(&reader.len())
                && reader
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') =>
        {
            Some(format!("{path}?reader={reader}"))
        }
        Some(_) => None,
    }
}

/// Why the Controller did not pass a request on.
struct Refusal(StatusCode, &'static str);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (
            self.0,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": {"code": self.1}})),
        )
            .into_response()
    }
}

/// A permanent refusal: the reader stops asking, reads the status again and
/// falls back to the block route.
const NOT_CONNECTED: Refusal = Refusal(StatusCode::CONFLICT, "translator_not_connected");
const UNKNOWN: Refusal = Refusal(StatusCode::NOT_FOUND, "unknown_translation");
const UNAVAILABLE: Refusal = Refusal(StatusCode::BAD_GATEWAY, "translator_unavailable");

pub(super) struct Translator {
    pub(super) connection: Connection,
    pub(super) owner: String,
}

impl Translator {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Bytes>,
        deadline: Instant,
    ) -> Result<reqwest::Response, Refusal> {
        let mut request = self.connection.request(method, path, &self.owner);
        if let Some(body) = body {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let response = match timeout_at(deadline, request.send()).await {
            Ok(Ok(response)) => response,
            // The error can hold the service's address; its kind is enough.
            Ok(Err(error)) => {
                tracing::warn!(
                    connect = error.is_connect(),
                    "document translator request failed"
                );
                return Err(UNAVAILABLE);
            }
            Err(error) => {
                tracing::warn!(%error, "document translator did not answer in time");
                return Err(UNAVAILABLE);
            }
        };
        let status = response.status();
        // The browser would read these as its own session being refused.
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            tracing::error!("the document translator refused the Controller");
            return Err(UNAVAILABLE);
        }
        if status.is_success() || status.is_client_error() {
            Ok(response)
        } else {
            tracing::warn!(status = status.as_u16(), "document translator failed");
            Err(UNAVAILABLE)
        }
    }

    pub(super) async fn forward(
        &self,
        method: Method,
        path: &str,
        body: Option<Bytes>,
    ) -> Response {
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        match self.send(method, path, body, deadline).await {
            Ok(response) => answer(response, deadline).await,
            Err(refusal) => refusal.into_response(),
        }
    }

    pub(super) async fn stream(
        &self,
        path: &str,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Response {
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        let response = match self.send(Method::GET, path, None, deadline).await {
            Ok(response) => response,
            Err(refusal) => return refusal.into_response(),
        };
        if !response.status().is_success() {
            return answer(response, deadline).await;
        }
        let end = async move {
            tokio::select! {
                () = tokio::time::sleep(STREAM_LIFETIME) => {}
                _ = shutdown.wait_for(|stopping| *stopping) => {}
            }
        };
        let events = response.bytes_stream().take_until(Box::pin(end));
        with_headers(
            StatusCode::OK,
            "text/event-stream",
            Body::from_stream(events),
        )
    }
}

/// Pass on a complete answer: the browser never gets a part of one as success.
async fn answer(response: reqwest::Response, deadline: Instant) -> Response {
    let status = response.status();
    if let Ok(Ok(body)) = timeout_at(deadline, response.bytes()).await {
        with_headers(status, "application/json", Body::from(body))
    } else {
        tracing::warn!("document translator did not finish its answer");
        UNAVAILABLE.into_response()
    }
}

/// None of the service's own headers reach the browser.
fn with_headers(status: StatusCode, content_type: &'static str, body: Body) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

#[cfg(test)]
mod tests;
