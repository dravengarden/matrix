#[path = "fleet.rs"]
pub(super) mod fleet;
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
                let data = tokio::task::spawn_blocking(move || snapshot(headers))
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

pub(super) fn routes(cfg: &Config, all: &Routes, db: Journal, machines: Arc<Machines>) -> Router {
    let mut api = Router::new();
    if cfg.settings_usage {
        let quota = cfg.settings_quota;
        if quota {
            api = api.merge(refresh(all.clone(), machines.clone()));
        }
        let db = db.clone();
        let accounts = all.clone();
        api = api.merge(read_with("/v1/settings/usage", move |headers| {
            let label_requested = headers
                .get(crate::http::READS)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("observed:"));
            let at = now();
            let mut usage = Vec::new();
            for (label, route) in &accounts {
                let Some(a) = route.account.as_ref().filter(|a| a.provider == "codex") else {
                    // Older pages decode strictly and know one kind of quota.
                    if quota
                        && headers.get("matrix-quota").is_some_and(|v| v == "limits")
                        && let Some(a) = route
                            .account
                            .as_ref()
                            .filter(|a| a.provider == "antigravity")
                        && let Some(g) = a.generation()
                        && let Some(q) =
                            db.read_with(|tx| crate::join::quota::latest(tx, label, g))?
                    {
                        usage.push(AccountReading {
                            since_ms: None,
                            quota: Some(q),
                            label: label.clone(),
                            observed: None,
                            turn: None,
                        });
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
                    quota: None,
                    label: label.clone(),
                    observed: None,
                    turn: None,
                };
                for (scope, place) in places(&accounts, label) {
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
                    if windows {
                        let quota = db.read_with(|tx| crate::join::quota::latest(tx, scope, g))?;
                        reading.quota = newer(reading.quota, quota, |q| q.read_ms);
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
        api = api.merge(read("/v1/settings/providers", move || {
            let providers = accounts
                .values()
                .filter(|r| {
                    r.account.as_ref().is_some_and(|a| {
                        !a.another_place(&r.scope)
                            && matches!(
                                a.provider.as_str(),
                                "codex"
                                    | "antigravity"
                                    | "grok"
                                    | "codex-deepseek"
                                    | "deepseek-harness"
                                    | "matrix-pi-openai"
                            )
                    })
                })
                .map(|r| provider(r, &primary, sign_in))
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
                    maximum: a.policy.limits.sessions_at_once.into(),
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
fn holders(route: &Route) -> Result<Vec<String>> {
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
    let available = installed && !uncertain && state.owner == ac::Owner::New;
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
    if state.owner != ac::Owner::New || !a.admitted || state.admitted != Some(true) {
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
            && matches!(a.provider.as_str(), "codex" | "antigravity" | "grok")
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
                && a.provider == "codex"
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

// The Machine ends its reader after 25 seconds, the page waits for 30.
const READER: Duration = Duration::from_secs(28);

/// One press, one question. The body of a refusal is one fixed word.
async fn refresh_limits(
    route: Option<Route>,
    machines: Arc<Machines>,
) -> (StatusCode, &'static str) {
    let Some(route) = route else {
        return (StatusCode::NOT_FOUND, "");
    };
    let db = route.service.journal().clone();
    let scope = route.scope.clone();
    let asked = tokio::task::spawn_blocking(move || {
        let row = provider(&route, "", false)?;
        anyhow::ensure!(
            row.signed_in
                && !row.pending
                && !row.uncertain
                && row.holds.is_empty()
                && route.guard.valid(),
            "account unavailable"
        );
        let at = now();
        let db = route.service.journal();
        machines
            .read_limits(&route, at, &|at| {
                crate::join::quota::reserve_limits(db, &route.scope, at)
            })
            .map(|r| r.map(|r| (r, row.generation)))
    })
    .await;
    let (answer, generation) = match asked {
        Ok(Ok(Some(asked))) => asked,
        Ok(Ok(None)) => return (StatusCode::TOO_MANY_REQUESTS, ""),
        _ => return (StatusCode::CONFLICT, ""),
    };
    match tokio::time::timeout(READER, answer).await {
        Ok(Ok(Ok(quota))) => {
            let saved = tokio::task::spawn_blocking(move || {
                crate::join::quota::record_limits(&db, &scope, generation, &quota)
            })
            .await;
            if matches!(saved, Ok(Ok(()))) {
                (StatusCode::NO_CONTENT, "")
            } else {
                (StatusCode::SERVICE_UNAVAILABLE, "")
            }
        }
        Ok(Ok(Err(code))) => (StatusCode::BAD_GATEWAY, code),
        Ok(Err(_)) => (StatusCode::BAD_GATEWAY, "no_reading"),
        Err(_) => (StatusCode::GATEWAY_TIMEOUT, ""),
    }
}

/// Ask one worker of this place. `false` says that none can answer.
fn read_windows(machines: &Machines, route: &Route, at: u64) -> Result<bool, Error> {
    let row = provider(route, "", false).map_err(|_| Error::Account)?;
    if !row.signed_in || row.pending || row.uncertain || !row.holds.is_empty() {
        return Err(Error::Account);
    }
    machines
        .link(&route.machine)
        .read_windows(&route.scope, row.generation, |b| {
            if !route.guard.valid()
                || route.account.as_ref().and_then(|a| a.generation()) != Some(row.generation)
                || route
                    .authority
                    .state(&route.scope)
                    .map_err(|_| Error::Account)?
                    .hold_for(None)
                    .is_some()
            {
                return Err(Error::Account);
            }
            match route
                .service
                .claim_windows(b, at)
                .map_err(|_| Error::Storage)?
            {
                Some(true) => Ok(Some(format!("windows:{at}"))),
                Some(false) => Err(Error::Limit),
                None => Ok(None),
            }
        })
}

fn refresh(routes: Routes, machines: Arc<Machines>) -> Router {
    use axum::{extract::Path, routing::post};
    let accounts = routes.clone();
    let readers = machines.clone();
    Router::new()
        .route(
            // Its own address: an older service answers 404 and asks nobody.
            "/v1/settings/limits/{label}",
            post(
                move |Extension(caller): Extension<Caller>, Path(label): Path<String>| async move {
                    let route = accounts.get(&label).cloned();
                    if let Err(status) = limits_target(
                        &caller,
                        route
                            .as_ref()
                            .and_then(|r| r.account.as_ref())
                            .map(|a| a.provider.as_str()),
                    ) {
                        return (status, "");
                    }
                    refresh_limits(route, readers).await
                },
            ),
        )
        .route(
            "/v1/settings/usage/{label}",
            post(
                move |Extension(caller): Extension<Caller>, Path(label): Path<String>| async move {
                    let route = routes.get(&label);
                    if let Err(status) = refresh_target(
                        &caller,
                        route
                            .and_then(|r| r.account.as_ref())
                            .map(|a| a.provider.as_str()),
                    ) {
                        return status;
                    }
                    let Some(db) = route.map(|r| r.service.journal().clone()) else {
                        return StatusCode::NOT_FOUND;
                    };
                    let at = now();
                    // A worker on any Machine of the account can answer.
                    let mut places: Vec<_> = places(&routes, &label)
                        .into_iter()
                        .map(|(_, r)| r.clone())
                        .collect();
                    let send = tokio::task::spawn_blocking(move || {
                        let last = places.pop().ok_or(Error::Account)?;
                        for route in places {
                            match read_windows(&machines, &route, at) {
                                Ok(false) | Err(Error::Account) => {}
                                answer => return answer.map(|sent| (route.scope, sent)),
                            }
                        }
                        read_windows(&machines, &last, at).map(|sent| (last.scope, sent))
                    })
                    .await;
                    let label = match send {
                        Ok(Ok((scope, true))) => scope,
                        Ok(Err(Error::Limit)) => return StatusCode::TOO_MANY_REQUESTS,
                        Ok(Ok((_, false))) => return StatusCode::CONFLICT,
                        _ => return StatusCode::SERVICE_UNAVAILABLE,
                    };
                    // Wait only for the answer to this click. Never resubmit on timeout.
                    for _ in 0..110 {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        match db.read_with(|tx| {
                            Ok(tx.query_row(
                                "SELECT reply FROM settings_quota WHERE scope=? AND attempted=?",
                                (&label, at),
                                |r| r.get::<_, Option<bool>>(0),
                            )?)
                        }) {
                            Ok(Some(true)) => return StatusCode::NO_CONTENT,
                            Ok(None) => {}
                            _ => return StatusCode::BAD_GATEWAY,
                        }
                    }
                    StatusCode::GATEWAY_TIMEOUT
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
