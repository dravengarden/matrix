#[path = "fleet.rs"]
pub(super) mod fleet;
#[path = "quotas.rs"]
pub(super) mod quotas;
#[path = "usage_range.rs"]
mod usage_range;
use super::*;
use crate::{account_contract::*, http::Caller};
use anyhow::Context;
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::get,
};
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;

type Routes = BTreeMap<String, Route>;

/// Every place of the account with this label, its own first.
fn places<'a>(all: &'a Routes, label: &str) -> Vec<(&'a String, &'a Route)> {
    let further = |r: &Route| {
        let a = r.account.as_ref();
        a.is_some_and(|a| a.another_place(&r.scope) && a.one_sign_in.as_deref() == Some(label))
    };
    all.get_key_value(label)
        .into_iter()
        .chain(all.iter().filter(|(_, r)| further(r)))
        .collect()
}

/// The stored limits of a Codex account on one Machine. A shared sign-in has
/// one row under its label, whichever Machine answered.
pub(in crate::host) fn codex_quota(
    db: &Journal,
    label: &str,
    scope: &str,
    place: &Route,
) -> Result<Option<crate::account_contract::Quota>> {
    let Some(login) = place.login() else {
        return Ok(None);
    };
    let row = if login.shared_codex().is_some() {
        label
    } else {
        scope
    };
    let Some(generation) = login.usage_login() else {
        return Ok(None);
    };
    db.read_with(|tx| crate::join::quota::latest(tx, row, generation))
}

fn newer<T>(a: Option<T>, b: Option<T>, at: impl Fn(&T) -> u64) -> Option<T> {
    a.into_iter().chain(b).max_by_key(at)
}

fn read<T: serde::Serialize + Send + 'static>(
    path: &str,
    snapshot: impl Fn() -> Result<T> + Send + Sync + 'static,
) -> Router {
    read_with(path, move |_| snapshot())
}

fn read_with<T: serde::Serialize + Send + 'static>(
    path: &str,
    snapshot: impl Fn(axum::http::HeaderMap) -> Result<T> + Send + Sync + 'static,
) -> Router {
    let snapshot = Arc::new(snapshot);
    Router::new().route(
        path,
        get(
            move |Extension(caller): Extension<Caller>, headers: axum::http::HeaderMap| async move {
                if !matches!(caller, Caller::Person { .. }) {
                    return Err(StatusCode::FORBIDDEN);
                }
                let data = tasks::blocking(move || snapshot(headers))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
                Ok(([(header::CACHE_CONTROL, "no-store")], Json(data)))
            },
        ),
    )
}

fn database_bytes(root: &std::path::Path) -> Result<u64> {
    Ok(std::fs::metadata(root.join("ledger.sqlite"))?.len())
}

pub(super) fn routes(
    cfg: &Config,
    all: &Routes,
    db: Journal,
    machines: Arc<Machines>,
    quotas: Option<Arc<quotas::Quotas>>,
) -> Router {
    let mut api = Router::new();
    if cfg.settings_usage {
        let quota = quotas.is_some();
        if let Some(quotas) = &quotas {
            api = api.merge(refresh(all.clone(), quotas.clone()));
            if cfg.settings_reset && !db.needs_review() {
                api = api.merge(quotas::resets::routes(quotas.clone()));
            }
        }
        api = api.merge(usage_range::ranges(all.clone(), db.clone()));
        let db = db.clone();
        let accounts = all.clone();
        api = api.merge(read_with("/v1/settings/usage", move |headers| {
            let label_requested = headers
                .get(crate::http::READS)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("observed:"));
            let at = now();
            let mut usage = Vec::new();
            // Its own opt-in: an older page decodes strictly.
            let paced = |label: &str| {
                quotas
                    .as_ref()
                    .filter(|_| headers.get("matrix-refresh").is_some_and(|v| v == "state"))
                    .map(|quotas| quotas.state(label))
                    .transpose()
                    .map(Option::flatten)
            };
            for (label, route) in &accounts {
                let Some(a) = route.account.as_ref().filter(|a| a.provider == "codex") else {
                    // Older pages decode strictly and know one kind of quota.
                    if quota
                        && headers.get("matrix-quota").is_some_and(|v| v == "limits")
                        && let Some(a) = route
                            .account
                            .as_ref()
                            .filter(|a| a.provider == "antigravity")
                        && let Some(g) = a.native.as_ref().and_then(|l| l.usage_login())
                    {
                        let quota = db.read_with(|tx| crate::join::quota::latest(tx, label, g))?;
                        let refresh = paced(label)?;
                        if quota.is_some() || refresh.is_some() {
                            usage.push(AccountReading {
                                since_ms: None,
                                quota,
                                refresh,
                                label: label.clone(),
                                observed: None,
                                turn: None,
                            });
                        }
                    }
                    continue;
                };
                if a.another_place(label) {
                    continue;
                }
                let windows = quota
                    && headers
                        .get(crate::http::READS)
                        .is_some_and(|v| v == "windows");
                // A separate opt-in preserves both older strict decoders and
                // the existing observed/window requests on an older service.
                let coverage = headers.get("matrix-coverage").is_some_and(|v| v == "since");
                let mut reading = AccountReading {
                    since_ms: None,
                    refresh: paced(label)?,
                    quota: None,
                    label: label.clone(),
                    observed: None,
                    turn: None,
                };
                for (scope, place) in places(&accounts, label) {
                    if windows {
                        let quota = codex_quota(&db, label, scope, place)?;
                        reading.quota = newer(reading.quota, quota, |q| q.read_ms);
                    }
                    let Some(g) = place.account.as_ref().and_then(|a| a.generation()) else {
                        continue;
                    };
                    let text: Option<String> = db.read_with(|tx| {
                        Ok(tx
                            .query_row(
                                "SELECT reading FROM settings_turn WHERE scope=? AND generation=?",
                                (scope, g),
                                |r| r.get(0),
                            )
                            .optional()?)
                    })?;
                    let turn: Option<TurnReading> =
                        text.map(|s| serde_json::from_str(&s)).transpose()?;
                    reading.turn = newer(reading.turn, turn, |t| t.read_ms);
                    if coverage {
                        let first =
                            db.read_with(|tx| crate::join::usage_totals::first(tx, scope, g, at))?;
                        reading.since_ms = reading.since_ms.into_iter().chain(first).min();
                    }
                    if label_requested == Some(label.as_str()) {
                        let more = db
                            .read_with(|tx| crate::join::usage_totals::windows(tx, scope, g, at))?;
                        reading.observed = Some(match reading.observed {
                            Some(all) => crate::join::usage_totals::add_windows(all, more),
                            None => more,
                        });
                    }
                }
                usage.push(reading);
            }
            Ok(SettingsSnapshot {
                about: None,
                capacity: None,
                machines: None,
                providers: None,
                usage: Some(usage),
            })
        }));
    }
    if cfg.settings_providers {
        let accounts = all.clone();
        let primary = cfg.scope.clone();
        let sign_in = cfg.settings_login;
        let browser_login = cfg.offers().session_login;
        api = api.merge(read_with("/v1/settings/providers", move |headers| {
            // Older pages read one row per account. Only the sign-in picker
            // requests the separate, configured places of a shared account.
            let places = browser_login
                && headers
                    .get("x-matrix-login-places")
                    .is_some_and(|h| h == "1");
            let providers = accounts
                .values()
                .filter(|r| {
                    r.account.as_ref().is_some_and(|a| {
                        (!a.another_place(&r.scope)
                            || (places && r.login().is_some_and(|l| l.codex_place())))
                            && (a.fresh()
                                || matches!(
                                    a.provider.as_str(),
                                    "codex"
                                        | "antigravity"
                                        | "grok"
                                        | "codex-deepseek"
                                        | "deepseek-harness"
                                        | "matrix-pi-deepseek"
                                        | "claude-deepseek"
                                        | "matrix-pi-openai"
                                ))
                    })
                })
                .map(|r| {
                    let mut row = provider(r, &primary, sign_in)?;
                    if places && let Some(login) = r.login().filter(|l| l.codex_place()) {
                        row.can_login &= login.can_run_device_login();
                    }
                    Ok(row)
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(SettingsSnapshot {
                about: None,
                capacity: None,
                machines: None,
                providers: Some(providers),
                usage: None,
            })
        }));
    }
    if cfg.settings_machines {
        let accounts = all.clone();
        api = api.merge(read("/v1/settings/machines", move || {
            let mut rows = machines.inventory(false);
            for account in accounts.values().filter(|r| r.account.is_some()) {
                if let Some(row) = rows.iter_mut().find(|m| m.machine == account.machine) {
                    row.used += holders_on(account)?.len() as u64;
                }
            }
            Ok(SettingsSnapshot {
                about: None,
                capacity: None,
                machines: Some(rows),
                providers: None,
                usage: None,
            })
        }));
    }
    if cfg.settings_capacity {
        let accounts = all.clone();
        api = api.merge(read("/v1/settings/capacity", move || {
            let mut rows = Vec::new();
            for (label, route) in &accounts {
                let Some(a) = &route.account else { continue };
                if a.another_place(label) {
                    continue;
                }
                rows.push(CapacityRow {
                    label: label.clone(),
                    machine: route.machine.clone(),
                    maximum: a.current().limits.sessions_at_once.into(),
                    holders: holders(route)?,
                });
            }
            Ok(SettingsSnapshot {
                about: None,
                capacity: Some(rows),
                machines: None,
                providers: None,
                usage: None,
            })
        }));
    }
    if cfg.settings_about {
        if cfg.settings_layout {
            api = api.merge(layout::routes(db.clone()));
        }
        let ledger = cfg.ledger.clone();
        api = api.merge(read("/v1/settings/metrics", move || {
            let bytes = database_bytes(&ledger)?;
            let status = std::fs::read_to_string("/proc/self/status")?;
            let kib: u64 = status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|line| line.split_whitespace().next())
                .context("resident size unavailable")?
                .parse()?;
            db.read_with(|tx| {
                let count = |sql| tx.query_row(sql, [], |row| row.get::<_, u64>(0));
                Ok(serde_json::json!({
                    "db_bytes": bytes,
                    "events_rows": count("SELECT count(*) FROM service_frames")?,
                    "sessions_live": count("SELECT count(*) FROM service_sessions LEFT JOIN service_trash USING(session) WHERE service_trash.session IS NULL")?,
                    "sessions_deleted": count("SELECT count(*) FROM service_trash")?,
                    "daemon_rss_bytes": kib.checked_mul(1024).context("invalid resident size")?,
                }))
            })
        }));
        api = api.merge(read("/v1/settings/about", || {
            Ok(SettingsSnapshot {
                about: Some(env!("CARGO_PKG_VERSION").into()),
                capacity: None,
                machines: None,
                providers: None,
                usage: None,
            })
        }));
    }
    api
}

// Same reservation as account-authority's sessions_at_once, including
// uncertain starts that have no positive end evidence.
pub(super) fn holders(route: &Route) -> Result<Vec<String>> {
    let state = route
        .authority
        .state(&route.scope)
        .map_err(|_| anyhow::anyhow!("account unavailable"))?;
    Ok(state
        .sessions
        .into_iter()
        .filter_map(|(id, s)| s.start.map(|_| id))
        .collect())
}

/// Only those on the Machine of this place.
fn holders_on(route: &Route) -> Result<Vec<String>> {
    let state = route
        .authority
        .state(&route.scope)
        .map_err(|_| anyhow::anyhow!("account unavailable"))?;
    let here = |s: &ac::Session| {
        let place = s.start.as_ref().map(|e| &e.attempt.place);
        place.is_some_and(|p| p.machine == route.machine)
    };
    Ok(state
        .sessions
        .into_iter()
        .filter_map(|(id, s)| here(&s).then_some(id))
        .collect())
}

fn provider(r: &Route, primary: &str, sign_in: bool) -> Result<ProviderRow> {
    let a = r.account.as_ref().context("missing account")?;
    let login = r.login().context("missing login")?;
    let (installed, pending, uncertain) = login.status()?;
    let state = r
        .authority
        .state(&r.scope)
        .map_err(|_| anyhow::anyhow!("account unavailable"))?;
    let generation = a.generation().unwrap_or_default();
    let signed_in = state
        .logins
        .get(&r.machine)
        .is_some_and(|l| a.holds_login(l));
    // The first sign-in of an account of its own is what opens it.
    let unopened = a.fresh() && !signed_in && state.owner != ac::Owner::New;
    let available = installed && !uncertain && (state.owner == ac::Owner::New || unopened);
    let mut holds: Vec<String> = state
        .holds
        .iter()
        .map(|h| {
            match h.reason.as_str() {
                "usageLimitExceeded" | "usage_limit" | "quota" | "rate_limited" => "Usage limit",
                "serverOverloaded" => "Provider overloaded",
                "verification_required" => "Verification required",
                "suspended" => "Account suspended",
                "location_unsupported" => "Location unsupported",
                "policy_violation" => "Provider policy",
                "login_rejected" => "Sign-in refused",
                "end_account_workers" => "Workers stopped",
                _ if h.lift == ac::Lift::Login => "New sign-in required",
                _ => "Provider refusal",
            }
            .into()
        })
        .collect();
    // What a person may lift. A hold of the sign-in ends with a new sign-in.
    let release: Vec<AccountHold> = state
        .holds
        .iter()
        .filter(|h| h.lift != ac::Lift::Login)
        .map(|h| AccountHold {
            id: h.id.to_string(),
            reason: h.reason.clone(),
            releasable: true,
            group: h.group.clone(),
        })
        .collect();
    if !unopened && (state.owner != ac::Owner::New || !a.admitted || state.admitted != Some(true)) {
        holds.push("Account not admitted".into());
    }
    if state.brake_unseen || state.looping {
        holds.push("Repeated restarts".into());
    }
    if r.service.workspace_hold().is_some() {
        holds.push("Workspace unavailable".into());
    }
    if !installed {
        holds.push("Machine or provider unavailable".into());
    }
    Ok(ProviderRow {
        label: r.scope.clone(),
        provider: a.provider.clone(),
        primary: primary == r.scope,
        signed_in,
        generation,
        holds,
        release: (!release.is_empty()).then_some(release),
        pending,
        uncertain,
        can_login: available
            && (a.fresh() || matches!(a.provider.as_str(), "codex" | "antigravity" | "grok"))
            && sign_in
            && (!signed_in
                || pending
                // The way to one sign-in for all Machines, and it ends nothing.
                || a.one_sign_in.is_some()
                || state.holds.iter().any(|h| h.lift == ac::Lift::Login)),
        sign_out: login.shared().map(|one| SignOut {
            waiting: one.waiting(),
        }),
        can_logout: if let Some(one) = login.shared() {
            one.can_sign_out()?
        } else {
            available
                && !pending
                && signed_in
                && (a.provider == "codex" || a.fresh())
                && login.can_logout()?
                && state.sessions.values().all(|s| s.start.is_none())
        },
    })
}

fn limits_target(caller: &Caller, provider: Option<&str>) -> Result<(), StatusCode> {
    match (caller, provider) {
        (Caller::Person { .. }, Some("antigravity")) => Ok(()),
        (Caller::Person { .. }, _) => Err(StatusCode::NOT_FOUND),
        _ => Err(StatusCode::FORBIDDEN),
    }
}

fn refresh_target(caller: &Caller, provider: Option<&str>) -> Result<(), StatusCode> {
    if !matches!(caller, Caller::Person { .. }) {
        return Err(StatusCode::FORBIDDEN);
    }
    if provider != Some("codex") {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(())
}

fn refresh(routes: Routes, quotas: Arc<quotas::Quotas>) -> Router {
    use axum::{extract::Path, routing::post};
    let accounts = routes.clone();
    let google = quotas.clone();
    let provider = |routes: &Routes, label: &str| {
        routes
            .get(label)
            .and_then(|r| r.account.as_ref())
            .map(|a| a.provider.clone())
    };
    Router::new()
        .route(
            // Its own address: an older service answers 404 and asks nobody.
            "/v1/settings/limits/{label}",
            post(
                move |Extension(caller): Extension<Caller>, Path(label): Path<String>| async move {
                    match limits_target(&caller, provider(&accounts, &label).as_deref()) {
                        Err(status) => (status, ""),
                        Ok(()) => google.refresh(&label).await.response(),
                    }
                },
            ),
        )
        .route(
            "/v1/settings/usage/{label}",
            post(
                move |Extension(caller): Extension<Caller>, Path(label): Path<String>| async move {
                    match refresh_target(&caller, provider(&routes, &label).as_deref()) {
                        Err(status) => status,
                        Ok(()) => quotas.refresh(&label).await.response().0,
                    }
                },
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    #[test]
    fn count_the_database_file_inside_the_ledger() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert!(database_bytes(root.path()).is_err());
        std::fs::write(root.path().join("ledger.sqlite"), [0; 8192])?;
        assert_eq!(database_bytes(root.path())?, 8192);
        Ok(())
    }

    #[test]
    fn only_a_person_and_the_subscription_provider_can_reach_the_link() {
        let person = Caller::Person {
            subject: "person".into(),
        };
        let agent = Caller::AgentSession {
            session: "n-test".into(),
        };
        for provider in [
            "claude",
            "claude-code",
            "antigravity",
            "matrix-pi-openai",
            "matrix-pi-anthropic",
            "codex-deepseek",
            "grok",
        ] {
            assert_eq!(
                refresh_target(&person, Some(provider)),
                Err(StatusCode::NOT_FOUND)
            );
            assert_eq!(
                limits_target(&person, Some(provider)),
                if provider == "antigravity" {
                    Ok(())
                } else {
                    Err(StatusCode::NOT_FOUND)
                }
            );
        }
        assert_eq!(
            refresh_target(&agent, Some("codex")),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(refresh_target(&person, Some("codex")), Ok(()));
        for provider in [Some("codex"), None] {
            assert_eq!(limits_target(&person, provider), Err(StatusCode::NOT_FOUND));
        }
        assert_eq!(
            limits_target(&agent, Some("antigravity")),
            Err(StatusCode::FORBIDDEN)
        );
    }

    #[tasks::test]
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
                    about: None,
                    capacity: None,
                    machines: None,
                    providers: None,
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
