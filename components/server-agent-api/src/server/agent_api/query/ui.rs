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
    let denied = || (StatusCode::NOT_FOUND, Json(problem("not_found"))).into_response();
    let Some(info) = state.hub.session_info(&id) else {
        return denied();
    };
    let meta = &info.meta;
    if state.query_release() == Profile::OFF
        || !auth.is_person()
        || meta.owner_user_id.as_deref() != Some(&auth.principal.user_id)
        || super::super::actions::preference_owner(&state, meta)
            .await
            .is_err()
    {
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
    let Ok(ledger) = super::super::Ledger::for_parent(store, &state.service_id, meta) else {
        return denied();
    };
    let principal = digest(&json!([
        "product",
        state.service_id,
        auth.principal.user_id,
        id
    ]));
    let reader = Reader {
        state: &state,
        meta,
        ledger: &ledger,
        query_budget: &Budget::default(),
    };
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
