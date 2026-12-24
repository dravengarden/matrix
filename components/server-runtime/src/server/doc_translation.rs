//! HTTP routes for optional read-only English-to-Chinese document translation
//! and cache management (`POST /api/doc-translation/blocks`,
//! `POST /api/doc-translation/cached`,
//! `DELETE /api/doc-translation/cache`, `GET /api/doc-translation/stats`), and
//! the reader's way to a document translation service (`translator`).
//!
//! The Codex route runs on a Machine with the owner's named Codex account
//! (`machine`); the Controller never reads or spawns with a credential file.

use super::*;
use crate::config::schema::{DOC_TRANSLATION_DAILY_TOKEN_BUDGET, DOC_TRANSLATION_MAX_CONCURRENCY};
use crate::provider_account::ProviderAccountId;
use crate::store::preferences::{DOC_TRANSLATION_SCOPE, DocTranslationPreferences};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub mod machine;
pub mod openai_compat;
pub mod prompt;
pub mod route;
pub mod service;
#[cfg(test)]
mod tests;
pub mod translator;
pub mod validator;

use route::RouteIdentity;
use service::{BlockInput, FlightScope, TranslationCoordinator, codex_account_bucket};

const MAX_REQUEST_BYTES: usize = 256 * 1024;
const MAX_BLOCKS_PER_REQUEST: usize = 64;
/// A cache-only lookup calls no provider, so a reader can ask for a whole
/// ordinary document at once.
const MAX_CACHED_BLOCKS_PER_REQUEST: usize = 512;

pub fn routes(shutdown: watch::Receiver<bool>) -> Router<Arc<AppState>> {
    let coordinator = Arc::new(TranslationCoordinator::default().stopping_with(shutdown));
    Router::new()
        .route(
            "/api/doc-translation/blocks",
            post(translate_blocks).layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES)),
        )
        .route(
            "/api/doc-translation/cached",
            post(cached_blocks).layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES)),
        )
        .route("/api/doc-translation/cache", delete(clear_cache))
        .route("/api/doc-translation/stats", get(stats))
        .merge(translator::routes())
        .layer(Extension(coordinator))
}

/// Find the cache in the open Home. After a failure it stays in the main Store;
/// that costs translations made since, never a wrong one.
pub async fn start(store: Option<&Store>, home: &home_admission_http::HomeAdmissionHttpService) {
    let (Some(store), Some(ledger)) = (store, home.ledger().await) else {
        return;
    };
    if let Err(error) = store.connect_doc_translations(&ledger).await {
        tracing::error!(
            error = format!("{error:#}"),
            "the translation cache is not in the Home"
        );
    }
}

#[derive(Deserialize)]
struct TranslateRequest {
    #[serde(default)]
    target_lang: Option<String>,
    blocks: Vec<BlockInput>,
}

#[derive(Deserialize)]
struct ClearCacheQuery {
    #[serde(default)]
    route_hash: Option<String>,
}

/// Resolve who and what a request translates with, before any single-flight
/// lookup: an API-key route's bucket, or the Codex route's named account and
/// Machine choice. An unresolved account becomes the scope's refusal.
pub async fn flight_scope(
    state: &Arc<AppState>,
    owner: &str,
    prefs: &DocTranslationPreferences,
    route: &RouteIdentity,
) -> FlightScope {
    if route.provider_kind != super::provider_accounts::translation::PROVIDER {
        return FlightScope::api(owner, route);
    }
    let machine = prefs
        .machine_id
        .clone()
        .unwrap_or_else(|| "auto".to_owned());
    let preferred = prefs
        .account_id
        .as_deref()
        .and_then(|id| id.parse::<ProviderAccountId>().ok());
    match super::provider_accounts::translation::resolve(&state.accounts, owner, preferred.as_ref())
        .await
    {
        Ok(account) => FlightScope {
            owner: owner.to_owned(),
            account_id: Some(account.id.as_str().to_owned()),
            account_label: Some(account.label.clone()),
            bucket: codex_account_bucket(account.id.as_str()),
            refusal: None,
            codex: Some(Arc::new(machine::MachineDispatch {
                state: Arc::clone(&state.accounts),
                owner: owner.to_owned(),
                pinned: prefs.machine_id.clone(),
                account,
            })),
            machine,
        },
        Err(refusal) => {
            let label = refusal.label.clone().unwrap_or_default();
            FlightScope {
                owner: owner.to_owned(),
                account_id: None,
                account_label: refusal.label,
                bucket: codex_account_bucket("unresolved"),
                refusal: Some(machine::degraded_error(refusal.code, &label)),
                codex: None,
                machine,
            }
        }
    }
}

pub(super) async fn load_preferences(state: &AppState, owner: &str) -> DocTranslationPreferences {
    let Some(store) = state.store.as_ref() else {
        return DocTranslationPreferences::default();
    };
    match store.preferences(owner, DOC_TRANSLATION_SCOPE).await {
        Ok(Some(prefs)) => DocTranslationPreferences::from_value(&prefs.values),
        _ => DocTranslationPreferences::default(),
    }
}

fn too_many_blocks(limit: usize) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "error": {
                "code": "too_many_blocks",
                "message": format!("at most {limit} blocks per request")
            }
        })),
    )
        .into_response()
}

/// The verified cache hits among the blocks. It resolves no account, calls no
/// provider and spends no budget; blocks without a hit are left out.
async fn cached_blocks(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Json(req): Json<TranslateRequest>,
) -> Response {
    if req.blocks.len() > MAX_CACHED_BLOCKS_PER_REQUEST {
        return too_many_blocks(MAX_CACHED_BLOCKS_PER_REQUEST);
    }
    let prefs = load_preferences(&state, &auth.principal.user_id).await;
    let route = RouteIdentity::from_preferences(&prefs);
    let results = if prefs.enabled {
        let target_lang = req
            .target_lang
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| prefs.target_lang.clone());
        service::cached_results(state.store.as_ref(), &route, &target_lang, &req.blocks).await
    } else {
        Vec::new()
    };
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "provider_model": route.provider_model_label(),
            "results": results,
        })),
    )
        .into_response()
}

async fn translate_blocks(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Extension(coordinator): Extension<Arc<TranslationCoordinator>>,
    Json(req): Json<TranslateRequest>,
) -> Response {
    if req.blocks.len() > MAX_BLOCKS_PER_REQUEST {
        return too_many_blocks(MAX_BLOCKS_PER_REQUEST);
    }
    let prefs = load_preferences(&state, &auth.principal.user_id).await;
    let route = RouteIdentity::from_preferences(&prefs);
    if !prefs.enabled {
        return (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "provider_model": route.provider_model_label(),
                "degraded_reason": "Document translation is disabled in Settings.",
                "results": [],
            })),
        )
            .into_response();
    }
    let target_lang = req
        .target_lang
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| prefs.target_lang.clone());
    let cfg = state.service_config.current();
    let max_concurrency = usize::try_from(cfg.get(&DOC_TRANSLATION_MAX_CONCURRENCY)).unwrap_or(2);
    let daily_budget = cfg.get(&DOC_TRANSLATION_DAILY_TOKEN_BUDGET);

    let scope = flight_scope(&state, &auth.principal.user_id, &prefs, &route).await;
    let response = coordinator
        .translate_blocks(
            state.store.clone(),
            route,
            scope,
            target_lang,
            req.blocks,
            max_concurrency,
            daily_budget,
        )
        .await;
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(response),
    )
        .into_response()
}

async fn clear_cache(
    State(state): State<Arc<AppState>>,
    Extension(_auth): Extension<AuthenticatedProductRequest>,
    Query(query): Query<ClearCacheQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": {"code": "store_unavailable"}})),
        )
            .into_response();
    };
    let deleted = match store
        .clear_doc_translation_cache(query.route_hash.as_deref())
        .await
    {
        Ok(n) => n,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({"error": {"code": "cache_clear_failed"}})),
            )
                .into_response();
        }
    };
    let stats = store.doc_translation_cache_stats().await.ok();
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "deleted_rows": deleted,
            "stats": stats,
        })),
    )
        .into_response()
}

async fn stats(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Extension(coordinator): Extension<Arc<TranslationCoordinator>>,
) -> Response {
    let prefs = load_preferences(&state, &auth.principal.user_id).await;
    let route = RouteIdentity::from_preferences(&prefs);
    let cfg = state.service_config.current();
    let daily_budget = cfg.get(&DOC_TRANSLATION_DAILY_TOKEN_BUDGET);
    let scope = flight_scope(&state, &auth.principal.user_id, &prefs, &route).await;
    let used = coordinator.daily_tokens_used(&scope.bucket);
    let last_machine = coordinator.last_machine(&scope.bucket);
    let (accounts, default_label) =
        if route.provider_kind == super::provider_accounts::translation::PROVIDER {
            super::provider_accounts::translation::choices(&state.accounts, &auth.principal.user_id)
                .await
                .unwrap_or_default()
        } else {
            (Vec::new(), None)
        };
    let connected = state.machine_control.connected_machine_ids();
    let machines: Vec<serde_json::Value> = state
        .machine_snapshots
        .load()
        .await
        .map(|machines| {
            machines
                .iter()
                .map(|machine| {
                    json!({"id": machine.id, "name": machine.display_name,
                        "connected": connected.contains(&machine.id)})
                })
                .collect()
        })
        .unwrap_or_default();
    let cache_stats = match state.store.as_ref() {
        Some(store) => store.doc_translation_cache_stats().await.ok(),
        None => None,
    };
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "enabled": prefs.enabled,
            "provider_model": route.provider_model_label(),
            "route_hash": route.route_hash(),
            "daily_tokens_used": used,
            "daily_token_budget": daily_budget,
            "stats": cache_stats,
            "account_id": scope.account_id,
            "account_label": scope.account_label,
            "account_degraded_reason": scope.refusal.as_ref().and_then(service::TranslateError::degraded_code),
            "last_machine_id": last_machine,
            "choices": {
                "accounts": accounts,
                "default_account_label": default_label,
                "machines": machines,
            },
        })),
    )
        .into_response()
}
