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

pub(super) const RECENT: &str = "recent sign-in required";

/// The rule that refused an edit, in fixed words. Only the missing fresh
/// sign-in has its own status: the person can do something about it here.
fn refusal(error: anyhow::Error) -> shelved::Refused {
    let text = error.to_string();
    if text == RECENT {
        return shelved::Refused::stating(Code::PRECONDITION_REQUIRED, RECENT);
    }
    [
        "stale settings",
        "unsupported override",
        "unsupported task preset",
        "preset needs target",
        "memory unavailable",
        "session unavailable",
    ]
    .into_iter()
    .find(|known| *known == text)
    .map_or_else(
        || shelved::conflict(error),
        |known| shelved::Refused::stating(Code::CONFLICT, known),
    )
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_session_tools(
      session TEXT PRIMARY KEY, policy TEXT NOT NULL) STRICT;",
    )?;
    Ok(())
}

pub(super) fn stored(tx: &Transaction<'_>, session: &str) -> Result<Option<SessionPolicy>> {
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

pub(super) fn policy(
    root: &Joined,
    tx: &Transaction<'_>,
    owner: &str,
    q: ToolRead,
    memory: bool,
    recent: bool,
) -> Result<SessionPolicy> {
    let session = &q.session;
    let reg = Joined::registration_in(tx, session)?.context("session unavailable")?;
    if q.change.is_some() {
        shelved::open(tx, session)?;
    }
    ensure!(
        reg.owner == Principal::Person(owner.into())
            && matches!(reg.provider.as_str(), "codex" | "antigravity")
            && !manage::resting(tx, session)?,
        "session unavailable"
    );
    let base = root.agent_defaults(tx, owner, &reg.provider)?;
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
    call_presets::validate(&row, &next, root.session_tiers, recent)?;
    validate_change(&row, &next, &base, memory, recent)?;
    if let Some(rules) = next.rules.as_mut() {
        let own = agent_defaults::read(tx, owner, &reg.provider)?;
        let old = row.rules.as_ref();
        (rules.memory_tools, rules.memory_recall) = root.memory_defaults.chosen(
            owner,
            &reg.provider,
            (
                old.and_then(|r| r.memory_tools).or(own.memory_tools),
                old.and_then(|r| r.memory_recall).or(own.memory_recall),
            ),
            (rules.memory_tools, rules.memory_recall),
        );
    }
    next.revision += 1;
    tx.execute("INSERT INTO service_session_tools VALUES(?,?) ON CONFLICT(session) DO UPDATE SET policy=excluded.policy",
        (session,serde_json::to_string(&next)?))?;
    Ok(next)
}

impl Joined {
    pub(crate) fn tools_routes(&self, on: bool, memory: bool) -> Router {
        if !on {
            return Router::new();
        }
        let root = self.clone();
        Router::new().route(
            "/v1/session-tools",
            post(
                move |Extension(w): Extension<Caller>,
                      Extension(auth): Extension<signin::SignIn>,
                      headers: axum::http::HeaderMap,
                      Json(q): Json<ToolRead>| async move {
                    let Caller::Person { subject } = w else {
                        return Err(shelved::Refused::from(Code::FORBIDDEN));
                    };
                    let data = tokio::task::spawn_blocking(move || {
                        ensure!(!root.db.needs_review(), "review required");
                        if q.change.is_some() {
                            auth.browser_edit(&headers, &subject, |recent| {
                                root.db.write_with(|tx| {
                                    policy(&root, tx, &subject, q, memory, recent())
                                })
                            })
                            .map_err(|_| anyhow::anyhow!("session authentication"))?
                        } else {
                            root.db
                                .read_with(|tx| policy(&root, tx, &subject, q, memory, false))
                        }
                    })
                    .await
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?
                    .map_err(refusal)?;
                    Ok(([(header::CACHE_CONTROL, "no-store")], Json(data)))
                },
            ),
        )
    }
}

// Evaluate the effective change, including a reset that restores a grant.
fn validate_change(
    before: &SessionPolicy,
    after: &SessionPolicy,
    base: &crate::preferences::AgentPolicy,
    memory: bool,
    recent: bool,
) -> Result<()> {
    let old = before.rules.as_ref();
    let new = after.rules.as_ref();
    let switches = |p: &SessionPolicy| {
        let r = p.rules.as_ref();
        (
            r.and_then(|x| x.memory_tools),
            r.and_then(|x| x.memory_recall),
        )
    };
    let (ot, or) = switches(before);
    let (nt, nr) = switches(after);
    ensure!(memory || (nt, nr) == (ot, or), "memory unavailable");
    if recent {
        return Ok(());
    }
    let widens = |a: Option<bool>, b: Option<bool>, default: Option<bool>| {
        b.or(default) == Some(true) && a.or(default) != Some(true)
    };
    ensure!(
        !widens(ot, nt, base.memory_tools)
            && !widens(or, nr, base.memory_recall)
            && !widens(
                old.and_then(|p| p.enabled),
                new.and_then(|p| p.enabled),
                Some(true)
            )
            && !widens(
                old.and_then(|p| p.self_calls),
                new.and_then(|p| p.self_calls),
                Some(true)
            )
            && old.and_then(|p| p.preferred.as_ref()) == new.and_then(|p| p.preferred.as_ref())
            && old.and_then(|p| p.targets.as_ref()).is_none_or(|ts| new
                .and_then(|p| p.targets.as_ref())
                .is_some_and(|ns| ns.iter().all(|v| ts.contains(v))))
            && old.and_then(|p| p.per_turn).unwrap_or(u64::MAX)
                >= new.and_then(|p| p.per_turn).unwrap_or(u64::MAX),
        RECENT
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    #[tokio::test]
    async fn a_refused_edit_says_which_rule_refused_it() -> Result<()> {
        let row = |rules: Value| -> SessionPolicy {
            serde_json::from_value(
                json!({"session":"n-x","provider":"codex","revision":0,"base":0,"rules":rules}),
            )
            .unwrap()
        };
        let before = row(json!({"enabled":false}));
        let choose = row(json!({"targets":["antigravity"],
            "antigravity_preset":"gemini-helium-high"}));
        let edit = |on, recent| call_presets::validate(&before, &choose, on, recent);
        edit(true, true)?;
        let base = serde_json::from_value(json!({"provider":"codex","revision":0}))?;
        let widened = validate_change(&before, &choose, &base, false, false);
        // Repeating what already counts is no wider, whoever set it.
        let same = row(json!({"memory_tools":true,"memory_recall":true}));
        let on = serde_json::from_value(
            json!({"provider":"codex","revision":0,"memory_tools":true,"memory_recall":true}),
        )?;
        validate_change(&row(json!({})), &same, &on, true, false)?;
        assert!(validate_change(&row(json!({})), &same, &base, true, false).is_err());
        for (error, status, text) in [
            (edit(true, false).unwrap_err(), 428, RECENT),
            (widened.unwrap_err(), 428, RECENT),
            (
                edit(false, true).unwrap_err(),
                409,
                "unsupported task preset",
            ),
            (anyhow::anyhow!("stale settings"), 409, "stale settings"),
            (anyhow::anyhow!("private detail"), 409, ""),
        ] {
            let answer = refusal(error).into_response();
            assert_eq!(answer.status(), status);
            let body = axum::body::to_bytes(answer.into_body(), 1024).await?;
            assert_eq!(body, text);
        }
        Ok(())
    }
}
