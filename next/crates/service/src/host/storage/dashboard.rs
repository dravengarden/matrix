use super::*;
use crate::{account_contract::*, http::Caller};
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::get,
};
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;

type Routes = BTreeMap<String, Route>;

fn read(
    path: &str,
    snapshot: impl Fn() -> Result<SettingsSnapshot> + Send + Sync + 'static,
) -> Router {
    let snapshot = Arc::new(snapshot);
    Router::new().route(
        path,
        get(move |Extension(caller): Extension<Caller>| async move {
            if !matches!(caller, Caller::Person { .. }) {
                return Err(StatusCode::FORBIDDEN);
            }
            let data = tokio::task::spawn_blocking(move || snapshot())
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            Ok(([(header::CACHE_CONTROL, "no-store")], Json(data)))
        }),
    )
}

pub(super) fn routes(cfg: &Config, all: &Routes, db: Journal) -> Router {
    let mut api = Router::new();
    if cfg.settings_usage {
        let accounts = all.clone();
        api = api.merge(read("/v1/settings/usage", move || {
            let mut usage = Vec::new();
            for (label, route) in &accounts {
                let Some(a) = route.account.as_ref().filter(|a| a.provider == "codex") else {
                    continue;
                };
                let generation = a.generation();
                let text: Option<String> = db.read_with(|tx| {
                    Ok(tx
                        .query_row(
                            "SELECT reading FROM settings_turn WHERE scope=? AND generation=?",
                            (label, generation),
                            |r| r.get(0),
                        )
                        .optional()?)
                })?;
                usage.push(AccountReading {
                    label: label.clone(),
                    turn: text.map(|s| serde_json::from_str(&s)).transpose()?,
                });
            }
            Ok(SettingsSnapshot { usage: Some(usage) })
        }));
    }
    api
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    #[tokio::test]
    async fn only_people_read_settings() {
        for (caller, status) in [
            (
                Caller::AgentSession {
                    session: "n-test".into(),
                },
                403,
            ),
            (
                Caller::Person {
                    subject: "owner".into(),
                },
                200,
            ),
        ] {
            let response = read("/test", || {
                Ok(SettingsSnapshot {
                    usage: Some(Vec::new()),
                })
            })
            .layer(Extension(caller))
            .oneshot(Request::get("/test").body(Body::empty()).unwrap())
            .await
            .unwrap();
            assert_eq!(response.status(), status);
            if status == 200 {
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            }
        }
    }
}
