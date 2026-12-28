//! Per-session call limits only narrow an owner's gateway settings. A saved
//! restriction remains effective when the editor is switched off.
use super::*;
use crate::preferences::{SessionPolicy, ToolRead};
use axum::{
    Extension, Json, Router,
    http::{StatusCode as Code, header},
    routing::post,
};
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_session_tools(
      session TEXT PRIMARY KEY, policy TEXT NOT NULL) STRICT;",
    )?;
    Ok(())
}

fn stored(tx: &Transaction<'_>, session: &str) -> Result<Option<SessionPolicy>> {
    let row: Option<String> = tx
        .query_row(
            "SELECT policy FROM service_session_tools WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    let Some(row) = row else { return Ok(None) };
    let policy: SessionPolicy = serde_json::from_str(&row)?;
    ensure!(
        policy.session == session && policy.revision > 0,
        "invalid policy"
    );
    Ok(Some(policy))
}

pub(super) fn restricted(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(stored(tx, session)?.is_some_and(|row| row.rules.is_some()))
}

pub(super) fn narrow(
    tx: &Transaction<'_>,
    session: &str,
    provider: &str,
    calls: &mut Value,
) -> Result<()> {
    let Some(rule) = stored(tx, session)?.and_then(|r| r.rules) else {
        return Ok(());
    };
    if rule.enabled == Some(false) {
        calls["enabled"] = json!(false);
    }
    if let Some(max) = rule.per_turn {
        calls["max_per_turn"] = json!(max.min(calls["max_per_turn"].as_u64().context("limit")?));
    }
    let targets = calls["targets"].as_array_mut().context("targets")?;
    targets.retain(|t| {
        (rule.self_calls != Some(false) || t["agent"] != provider)
            && rule
                .targets
                .as_ref()
                .is_none_or(|list| list.iter().any(|a| t["agent"] == *a))
    });
    let preferred = rule
        .preferred
        .map_or_else(|| calls["default"].clone(), Value::String);
    calls["default"] = if calls["targets"]
        .as_array()
        .context("targets")?
        .iter()
        .any(|t| t["agent"] == preferred)
    {
        preferred
    } else {
        json!("auto")
    };
    Ok(())
}

fn policy(tx: &Transaction<'_>, owner: &str, q: ToolRead) -> Result<SessionPolicy> {
    let session = &q.session;
    let reg = Joined::registration_in(tx, session)?.context("session unavailable")?;
    ensure!(
        reg.owner == Principal::Person(owner.into())
            && matches!(reg.provider.as_str(), "codex" | "antigravity")
            && !manage::resting(tx, session)?,
        "session unavailable"
    );
    let base = agent_defaults::read(tx, owner, &reg.provider)?;
    let mut row = stored(tx, session)?.unwrap_or_else(|| SessionPolicy {
        session: session.clone(),
        provider: reg.provider.clone(),
        revision: 0,
        base: 0,
        rules: None,
    });
    ensure!(row.provider == reg.provider, "provider changed");
    row.base = base.revision;
    let Some(mut next) = q.change else {
        return Ok(row);
    };
    ensure!(
        next.session == *session
            && next.provider == row.provider
            && next.revision == row.revision
            && next.base == row.base
            && next.revision < 9007199254740991,
        "stale settings"
    );
    if let Some(r) = &next.rules {
        let allowed = |target: &str| {
            matches!(target, "codex" | "antigravity")
                && base
                    .settings
                    .as_ref()
                    .is_none_or(|s| s.targets.iter().any(|v| v == target))
        };
        ensure!(
            r.enabled != Some(true)
                && r.self_calls != Some(true)
                && r.per_turn
                    .is_none_or(|v| matches!(v, 4 | 8 | 16 | 32 | 64 | 128)
                        && v <= base.settings.as_ref().map_or(8, |s| s.per_turn))
                && r.targets.as_ref().is_none_or(
                    |ts| ts.iter().all(|s| allowed(s)) && (ts.len() < 2 || ts[0] != ts[1])
                )
                && r.preferred.as_deref().is_none_or(|v| v == "auto"
                    || (allowed(v)
                        && r.targets
                            .as_ref()
                            .is_none_or(|ts| ts.iter().any(|s| s == v)))),
            "unsupported override"
        );
    }
    next.revision += 1;
    tx.execute("INSERT INTO service_session_tools VALUES(?,?) ON CONFLICT(session) DO UPDATE SET policy=excluded.policy",
        (session,serde_json::to_string(&next)?))?;
    Ok(next)
}

impl Joined {
    pub(crate) fn tools_routes(&self, on: bool) -> Router {
        if !on {
            return Router::new();
        }
        let root = self.clone();
        Router::new().route(
            "/v1/session-tools",
            post(
                move |Extension(w): Extension<Caller>, Json(q): Json<ToolRead>| async move {
                    let Caller::Person { subject } = w else {
                        return Err(Code::FORBIDDEN);
                    };
                    let data = tokio::task::spawn_blocking(move || {
                        ensure!(!root.db.needs_review(), "review required");
                        if q.change.is_some() {
                            root.db.write_with(|tx| policy(tx, &subject, q))
                        } else {
                            root.db.read_with(|tx| policy(tx, &subject, q))
                        }
                    })
                    .await
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?
                    .map_err(|_| Code::CONFLICT)?;
                    Ok(([(header::CACHE_CONTROL, "no-store")], Json(data)))
                },
            ),
        )
    }
}
