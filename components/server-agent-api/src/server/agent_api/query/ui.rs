//! The product UI uses the same reader and reservations. This route never
//! constructs an agent grant or gives the browser a broker execution handle.
use super::*;
use crate::server::{AppState, AuthenticatedProductRequest};
use axum::{
    Json,
    body::Bytes,
    extract::{Extension, Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use std::sync::Arc;

pub(in crate::server) async fn product_query(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    respond(state, auth, Some(id), body).await
}

pub(in crate::server) async fn catalog_query(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    body: Bytes,
) -> Response {
    let mut response = respond(state, auth, None, body).await;
    response.headers_mut().insert(
        "matrix-agent-placement",
        axum::http::HeaderValue::from_static("1"),
    );
    response
}

async fn respond(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: Option<String>,
    body: Bytes,
) -> Response {
    let mut response = read(state, auth, id, body).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

async fn read(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: Option<String>,
    body: Bytes,
) -> Response {
    let denied = || (StatusCode::NOT_FOUND, Json(problem("not_found"))).into_response();
    if !auth.is_person() || state.query_release() == Profile::OFF {
        return denied();
    }
    let owner = &auth.principal.user_id;
    let info = id.as_ref().and_then(|id| state.hub.session_info(id));
    let meta = info.as_ref().map(|i| &i.meta);
    if id.is_some() && meta.and_then(|m| m.owner_user_id.as_ref()) != Some(owner) {
        return denied();
    }
    if body.len() > 16384 {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(problem(EXPENSIVE))).into_response();
    }
    let Ok(q) = cowboy::portolan::compiler::closed_json(&body) else {
        return (StatusCode::BAD_REQUEST, Json(problem(INVALID))).into_response();
    };
    let Some(store) = state.store.clone() else {
        return denied();
    };
    let Ok(ledger) = meta
        .map(|m| super::super::Ledger::for_parent(store, &state.service_id, m))
        .transpose()
    else {
        return denied();
    };
    let principal = digest(&json!(["product", state.service_id, owner, id]));
    let key = digest(&json!(["product", state.service_id, owner]));
    let reader = Reader {
        state: &state,
        owner,
        meta,
        ledger: ledger.as_ref(),
        budget_key: &key,
        query_budget: &Budget::default(),
    };
    if reader.profile().await.is_none() {
        return denied();
    }
    let Ok(mut result) = evaluate_batch(&reader, json!({"queries":[q]}), &principal).await else {
        return denied();
    };
    let value = result[0].take();
    if let Some(seconds) = value["Retry-After"].as_u64() {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, seconds.to_string())],
            Json(value),
        )
            .into_response();
    }
    ([(header::CACHE_CONTROL, "private, no-store")], Json(value)).into_response()
}
