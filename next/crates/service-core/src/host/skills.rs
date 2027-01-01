//! The owner alone edits preferences. Workers have no HTTP access to them.
use super::{Config, calls::Mode};
use crate::{http::Caller, join::skills, preferences::SkillWrite};
use axum::{
    Extension, Json, Router,
    http::{StatusCode as Code, header},
    routing::get,
};
use ledger::Journal;
use serde_json::json;

pub(super) fn enabled(cfg: &Config) -> bool {
    cfg.settings_integration && cfg.agent_calls.is_some_and(|p| p.mode != Mode::List)
}
pub(super) fn routes(cfg: &Config, db: Journal) -> Router {
    if !enabled(cfg) {
        return Router::new();
    }
    let reader = db.clone();
    let delegation = cfg.agent_create;
    Router::new().route(
        "/v1/settings/skills",
        get(move |Extension(who): Extension<Caller>| async move {
            let Caller::Person { subject } = who else {
                return Err(Code::FORBIDDEN);
            };
            let data = tokio::task::spawn_blocking(move || {
                reader.read_with(|tx| skills::snapshot(tx, &subject))
            })
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or(Code::SERVICE_UNAVAILABLE)?;
            Ok(([(header::CACHE_CONTROL, "no-store")], Json(data)))
        })
        .put(
            move |Extension(who): Extension<Caller>,
                  Extension(auth): Extension<signin::SignIn>,
                  headers: axum::http::HeaderMap,
                  Json(q): Json<SkillWrite>| async move {
                let Caller::Person { subject } = who else {
                    return Err(Code::FORBIDDEN);
                };
                if !delegation
                    && q.changes
                        .delegation
                        .as_ref()
                        .is_some_and(|d| d.codex.is_some())
                {
                    return Err(Code::CONFLICT);
                }
                let result = tokio::task::spawn_blocking(move || {
                    auth.browser_edit(&headers, &subject, |recent| {
                        db.write_with(|tx| skills::write(tx, &subject, q, recent()))
                    })
                })
                .await
                .map_err(|_| Code::SERVICE_UNAVAILABLE)??
                .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                Ok(match result {
                    None => (Code::OK, Json(json!({"ok":true}))),
                    Some(code) => (Code::CONFLICT, Json(json!({"error":{"code":code}}))),
                })
            },
        ),
    )
}
