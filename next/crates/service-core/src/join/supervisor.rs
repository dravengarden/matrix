//! Watches a session, if its person asks for it, for a limit of its account
//! that is used up while work waits. It tells the person once for each such
//! limit. It only looks: nothing is sent, switched or started.
use super::*;
use crate::account_contract::{Meter, Quota};
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::post,
};
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;
use std::time::Duration;

const LOOK: Duration = Duration::from_secs(5);
/// A child waits this long before its parent is told.
const CHILD_MS: u64 = 10 * 60 * 1000;
/// Older figures of an account prove nothing.
const READING_MS: u64 = 15 * 60 * 1000;
/// A limit without a known end stays one and the same while it is seen.
const ENDLESS_MS: u64 = 24 * 60 * 60 * 1000;
/// A refusal ends and comes back with the next attempt. That is one limit.
const GRACE_MS: u64 = 10 * 60 * 1000;
const HOUR_MS: u64 = 60 * 60 * 1000;

/// The messages of one caller whose watch is open and whose turn has not begun. All sessions have
/// `control::MAX_WATCHES` of these at most, and the past is never read.
const WAITING: &str = "SELECT w.child,w.prompt,w.created_ms,coalesce(a.title,'') FROM agent_watches w INDEXED BY agent_watch_open
 LEFT JOIN service_activity a ON a.session=w.child
 WHERE w.caller=?1 AND w.state='open' AND w.created_ms<=?2
 AND EXISTS(SELECT 1 FROM service_ops o WHERE o.session=w.child AND o.id='command:'||w.prompt)
 AND NOT EXISTS(SELECT 1 FROM service_ops o JOIN service_begin b ON b.attempt=o.attempt
 WHERE o.session=w.child AND o.id='command:'||w.prompt)
 ORDER BY w.created_ms,w.call LIMIT 256";

fn chosen(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(beside::get::<bool>(tx, &format!("supervised:{session}"))?.unwrap_or(false))
}

/// One that a person started, and that is neither in the Trash nor the helper
/// of another session.
fn eligible(tx: &Transaction<'_>, session: &str, reg: &Registration) -> Result<bool> {
    let helper: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE child=?)",
        [session],
        |r| r.get(0),
    )?;
    Ok(matches!(reg.owner, Principal::Person(_)) && !helper && !manage::resting(tx, session)?)
}

fn limit(reason: &str) -> bool {
    matches!(
        reason,
        "usageLimitExceeded" | "usage_limit" | "quota" | "rate_limited"
    )
}

fn provider_name(provider: &str) -> &str {
    match provider {
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        other => other,
    }
}

/// When this window is free again, if it is used up now.
fn used_up(used: u64, reset: Option<u64>, now: u64) -> Option<u64> {
    let reset = reset?;
    // Codex tells seconds.
    let reset = if reset < 1_000_000_000_000 {
        reset.saturating_mul(1000)
    } else {
        reset
    };
    (used >= 100 && reset > now).then_some(reset)
}

/// The usage group of a row, as the old service reads its name or its id.
fn row_group(name: &str, id: &str) -> Option<&'static str> {
    [name, id].into_iter().find_map(|text| {
        let text = text.trim().to_ascii_lowercase();
        if text.contains("argon") {
            Some("argon")
        } else if text.contains("gemini") {
            Some("gemini")
        } else if text.contains("claude") || text.contains("gpt") || text.starts_with("3p") {
            Some("claude_gpt")
        } else {
            None
        }
    })
}

/// Every window of the figures that is used up: its group, name and end.
fn windows(quota: &Quota, provider: &str, now: u64) -> Vec<(Option<String>, String, u64)> {
    if now < quota.read_ms || now - quota.read_ms > READING_MS {
        return Vec::new();
    }
    let meter = |meter: &Option<Meter>, name: &str| {
        let m = meter.as_ref()?;
        Some((None, name.to_owned(), used_up(m.used, m.reset, now)?))
    };
    let mut found: Vec<_> = [meter(&quota.short, "5h"), meter(&quota.week, "weekly")]
        .into_iter()
        .flatten()
        .collect();
    for row in quota.limits.iter().flatten() {
        if let Some(until) = used_up(row.used, row.reset, now) {
            let group = (provider == "antigravity")
                .then(|| row_group(&row.name, &row.id))
                .flatten();
            found.push((group.map(Into::into), row.name.clone(), until));
        }
    }
    found
}

fn figures(tx: &Transaction<'_>, account: &str) -> Result<Option<Quota>> {
    let text: Option<Option<String>> = tx
        .query_row(
            "SELECT reading FROM settings_quota WHERE scope=?",
            [account],
            |r| r.get(0),
        )
        .optional()?;
    Ok(text
        .flatten()
        .map(|s| serde_json::from_str(&s))
        .transpose()?)
}

/// What the provider refused on this account and still does.
fn refusals(tx: &Transaction<'_>, account: &str, now: u64) -> Result<Vec<account_authority::Hold>> {
    let state: Option<Vec<u8>> = tx
        .query_row(
            "SELECT state FROM snapshots WHERE scope=?",
            [account],
            |r| r.get(0),
        )
        .optional()?;
    let Some(state) = state else {
        return Ok(Vec::new());
    };
    let mut holds = account_authority::State::read(&state)
        .map_err(anyhow::Error::msg)?
        .holds;
    holds.retain(|h| h.lift != account_authority::Lift::Time || h.until_day_ms > now);
    Ok(holds)
}

/// The used-up limits of one account, a refusal of the provider first.
fn limits(
    tx: &Transaction<'_>,
    account: &str,
    provider: &str,
    now: u64,
) -> Result<Vec<SupervisorHold>> {
    let name = provider_name(provider);
    let hold = |group, reason, reset| SupervisorHold {
        account: account.into(),
        provider: provider.into(),
        group,
        reason,
        reset,
    };
    let mut found: Vec<_> = refusals(tx, account, now)?
        .into_iter()
        .filter(|h| limit(&h.reason))
        .map(|h| {
            let timed = h.lift == account_authority::Lift::Time;
            hold(
                h.group,
                format!("{name} usage limit reached"),
                timed.then_some(h.until_day_ms),
            )
        })
        .collect();
    if let Some(quota) = figures(tx, account)? {
        for (group, window, until) in windows(&quota, provider, now) {
            let reason = format!("{name} {} limit reached", short(&window));
            found.push(hold(group, reason, Some(until)));
        }
    }
    Ok(found)
}

fn short(text: &str) -> String {
    text.chars().take(200).collect()
}

/// The one that holds this group longest. An unknown group is held by each.
fn held(limits: Vec<SupervisorHold>, group: Option<&str>) -> Option<SupervisorHold> {
    limits
        .into_iter()
        .filter(|hold| match (&hold.group, group) {
            (Some(hold), Some(group)) => hold == group,
            _ => true,
        })
        .reduce(|best, next| if next.reset > best.reset { next } else { best })
}

impl Joined {
    /// The used-up limit that this session meets with its next turn.
    fn limit_of(
        &self,
        session: &str,
        reg: &Registration,
        now: u64,
    ) -> Result<Option<SupervisorHold>> {
        let account = reg.account().unwrap_or(&self.original);
        let all = self
            .db
            .read_with(|tx| limits(tx, account, &reg.provider, now))?;
        if all.is_empty() {
            return Ok(None);
        }
        let group = (reg.provider == "antigravity")
            .then(|| models::session_group(&self.db, session))
            .flatten();
        Ok(held(all, group))
    }

    /// Something of this session cannot go on before the limit ends.
    fn work_waits(&self, session: &str, reg: &Registration) -> Result<bool> {
        let row = self.reader(reg).summary(session, reg)?;
        Ok(row.queued > 0
            || matches!(row.start, Start::Held(_) | Start::Pending(_))
            || row.activity == Activity::Busy)
    }

    /// Messages to other sessions that wait there behind a used-up limit.
    fn waiting_children(
        &self,
        session: &str,
        reg: &Registration,
        now: u64,
    ) -> Result<Vec<SupervisorChild>> {
        let rows = self.db.read_with(|tx| {
            let mut stmt = tx.prepare_cached(WAITING)?;
            let rows = stmt
                .query_map((session, now.saturating_sub(CHILD_MS)), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<(String, String, u64, String)>>>()?;
            let mut found = Vec::new();
            for (child, prompt, since, title) in rows {
                if let Some(of) = Self::registration_in(tx, &child)?
                    && of.owner == reg.owner
                    && !manage::resting(tx, &child)?
                {
                    found.push((child, prompt, since, title, of));
                }
            }
            Ok(found)
        })?;
        let mut children = Vec::new();
        for (child, prompt, since, title, of) in rows {
            if let Some(hold) = self.limit_of(&child, &of, now)? {
                children.push(SupervisorChild {
                    title: if title.trim().is_empty() {
                        child.clone()
                    } else {
                        short(&title)
                    },
                    session: child,
                    prompt,
                    since,
                    hold,
                });
            }
        }
        Ok(children)
    }

    /// What is wrong now, if anything: the limit of the session itself goes
    /// before one of a child, as in the old service.
    fn supervised(&self, session: &str, reg: &Registration, now: u64) -> Result<SupervisorView> {
        let hold = match self.limit_of(session, reg, now)? {
            Some(hold) if self.work_waits(session, reg)? => Some(hold),
            _ => None,
        };
        Ok(SupervisorView {
            global: true,
            enabled: true,
            eligible: true,
            hold,
            children: self.waiting_children(session, reg, now)?,
            blocked: Vec::new(),
        })
    }

    /// Accounts on which nothing can start now, for the list of other agents.
    fn blocked_accounts(&self, reg: &Registration, now: u64) -> Result<Vec<BlockedAccount>> {
        let own = (self.original.as_str(), reg.provider.as_str());
        let accounts: Vec<_> = (self.members.iter())
            .map(|(scope, (provider, _))| (scope.as_str(), provider.as_str()))
            .chain(self.members.is_empty().then_some(own))
            .collect();
        self.db.read_with(|tx| {
            let mut blocked = BTreeSet::new();
            for (account, provider) in &accounts {
                for hold in limits(tx, account, provider, now)? {
                    blocked.insert((*account, hold.group));
                }
                for hold in refusals(tx, account, now)? {
                    blocked.insert((*account, hold.group));
                }
            }
            Ok(blocked
                .into_iter()
                .take(1024)
                .map(|(account, group)| BlockedAccount {
                    account: account.into(),
                    group,
                })
                .collect())
        })
    }

    fn supervise(&self, who: &Caller, ask: &SupervisorAsk, on: bool) -> Result<SupervisorView> {
        let s = &ask.session;
        ensure!(
            !self.db.needs_review() && self.owns_session(who.clone(), s),
            "unavailable"
        );
        let reg = self.registration(s)?;
        let (eligible, enabled) = match ask.enabled {
            None => self
                .db
                .read_with(|tx| Ok((eligible(tx, s, &reg)?, chosen(tx, s)?)))?,
            Some(wish) => self.db.write_with(|tx| {
                shelved::open(tx, s)?;
                ensure!(
                    eligible(tx, s, &reg)?,
                    "not accepted: this session cannot be supervised"
                );
                let key = format!("supervised:{s}");
                if wish {
                    beside::put(tx, &key, &true)?;
                } else {
                    tx.execute("DELETE FROM service_about_layout WHERE owner=?", [key])?;
                }
                Ok((true, wish))
            })?,
        };
        let now = (self.now)();
        let mut view = if on && eligible && enabled {
            self.supervised(s, &reg, now)?
        } else {
            SupervisorView {
                global: on,
                enabled: eligible && enabled,
                eligible,
                hold: None,
                children: Vec::new(),
                blocked: Vec::new(),
            }
        };
        if view.hold.is_some() || !view.children.is_empty() {
            view.blocked = self.blocked_accounts(&reg, now)?;
        }
        Ok(view)
    }

    fn supervision_on(&self) -> bool {
        self.everyday
            .current()
            .get(&matrix_config::schema::SESSIONS_SUPERVISOR_ENABLED)
    }

    /// One look at every chosen session. One that cannot be read holds up no
    /// other one. Returns how many notices were made.
    pub(crate) fn supervise_all(&self) -> Result<usize> {
        if self.push.is_none() || self.db.needs_review() || !self.supervision_on() {
            return Ok(0);
        }
        let (mut told, mut after) = (0, "supervised:".to_owned());
        loop {
            let keys = self.db.read_with(|tx| {
                Ok(tx
                    .prepare_cached(
                        "SELECT owner FROM service_about_layout
                         WHERE owner>? AND owner<'supervised;' ORDER BY owner LIMIT 256",
                    )?
                    .query_map([&after], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?)
            })?;
            let Some(last) = keys.last() else {
                return Ok(told);
            };
            after.clone_from(last);
            told += (keys.iter())
                .filter_map(|key| key.strip_prefix("supervised:"))
                .filter(|s| self.supervise_one(s).unwrap_or(false))
                .count();
        }
    }

    fn supervise_one(&self, session: &str) -> Result<bool> {
        let Some(reg) = self.find_registration(session)? else {
            return Ok(false);
        };
        if !self.db.read_with(|tx| eligible(tx, session, &reg))? {
            return Ok(false);
        }
        let now = (self.now)();
        let view = self.supervised(session, &reg, now)?;
        let holds: Vec<_> = (view.hold.into_iter())
            .chain(view.children.into_iter().map(|c| c.hold))
            .collect();
        let mut told = false;
        for hold in holds {
            if self.db.read_with(|tx| known(tx, &hold, now))? {
                continue;
            }
            told |= self.tell_limit(session, &hold, now)?;
        }
        Ok(told)
    }

    /// The same limit is told once, whatever number of sessions wait for it.
    fn tell_limit(&self, session: &str, hold: &SupervisorHold, now: u64) -> Result<bool> {
        let Some(push) = &self.push else {
            return Ok(false);
        };
        let quota = hold.group.as_deref().unwrap_or_default();
        let until = hold.reset.unwrap_or(now + ENDLESS_MS);
        self.db.write_with(|tx| {
            // Chosen still, and another session did not tell it meanwhile.
            if !chosen(tx, session)? || manage::muted(tx, session)? || known(tx, hold, now)? {
                return Ok(false);
            }
            let same = last(tx, hold)?.is_some_and(|until| until.saturating_add(GRACE_MS) > now);
            let mut told = told_of(tx, &hold.account)?;
            told.insert(quota.into(), until);
            beside::put(tx, &told_key(&hold.account), &told)?;
            if same {
                return Ok(false);
            }
            push.record(
                tx,
                session,
                &format!("limit:{}:{quota}", hold.account),
                Some(&until.to_string()),
                session_push::Kind::Limit,
                false,
            )?;
            Ok(true)
        })
    }

    pub(crate) fn supervisor_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/supervisor",
            post(
                move |Extension(who): Extension<Caller>, Json(ask): Json<SupervisorAsk>| async move {
                    if !matches!(who, Caller::Person { .. }) {
                        return Err(StatusCode::FORBIDDEN.into());
                    }
                    let view = tokio::task::spawn_blocking(move || {
                        let on = service.supervision_on();
                        service.supervise(&who, &ask, on)
                    })
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                    .map_err(|e| shelved::said(StatusCode::SERVICE_UNAVAILABLE, &e))?;
                    Ok::<_, shelved::Refused>(([(header::CACHE_CONTROL, "no-store")], Json(view)))
                },
            ),
        )
    }

    pub(crate) async fn watch_supervised(self, mut stop: tokio::sync::watch::Receiver<bool>) {
        while !*stop.borrow() {
            let service = self.clone();
            let _ = tokio::task::spawn_blocking(move || service.supervise_all()).await;
            tokio::select! {
                changed = stop.changed() => if changed.is_err() { break },
                () = tokio::time::sleep(LOOK) => {},
            }
        }
    }
}

/// What was told of an account: each group and when its limit ends.
fn told_of(tx: &Transaction<'_>, account: &str) -> Result<BTreeMap<String, u64>> {
    Ok(beside::get(tx, &told_key(account))?.unwrap_or_default())
}

fn told_key(account: &str) -> String {
    format!("limit-told:{account}")
}

fn last(tx: &Transaction<'_>, hold: &SupervisorHold) -> Result<Option<u64>> {
    let of = |quota: &str| {
        quota.is_empty()
            || hold
                .group
                .as_deref()
                .is_none_or(|g| g.is_empty() || g == quota)
    };
    Ok(told_of(tx, &hold.account)?
        .into_iter()
        .filter_map(|(quota, until)| of(&quota).then_some(until))
        .max())
}

/// Told already, and with an end that is still right. The figures and the
/// refusal of one limit name ends that differ a little.
fn known(tx: &Transaction<'_>, hold: &SupervisorHold, now: u64) -> Result<bool> {
    let until = hold.reset.unwrap_or(now + ENDLESS_MS);
    Ok(last(tx, hold)?.is_some_and(|last| last > now && until <= last.saturating_add(HOUR_MS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn quota(limits: &str) -> Quota {
        serde_json::from_str(&format!(r#"{{"read_ms":{NOW},"limits":{limits}}}"#)).unwrap()
    }
    fn holds(quota: &Quota, now: u64) -> Vec<SupervisorHold> {
        windows(quota, "antigravity", now)
            .into_iter()
            .map(|(group, reason, until)| SupervisorHold {
                account: "a".into(),
                provider: "antigravity".into(),
                group,
                reason,
                reset: Some(until),
            })
            .collect()
    }

    #[test]
    fn a_limit_holds_only_the_sessions_of_its_group() {
        let quota = quota(&format!(
            r#"[{{"id":"g","name":"Gemini weekly","used":100,"reset":{}}},
                {{"id":"3p-5h","name":"5h","used":100,"reset":{}}},
                {{"id":"g5","name":"Gemini 5h","used":99,"reset":{}}}]"#,
            NOW + 5000,
            NOW + 9000,
            NOW + 9000
        ));
        let reset = |group| held(holds(&quota, NOW), group).and_then(|h| h.reset);
        assert_eq!(reset(Some("gemini")), Some(NOW + 5000));
        assert_eq!(reset(Some("claude_gpt")), Some(NOW + 9000));
        assert_eq!(reset(None), Some(NOW + 9000));
        assert!(held(holds(&quota, NOW + 9000), None).is_none());
    }

    #[test]
    fn figures_from_the_future_or_too_old_prove_nothing() {
        let quota = quota(&format!(
            r#"[{{"id":"g","name":"Gemini","used":100,"reset":{}}}]"#,
            NOW + 9 * HOUR_MS
        ));
        assert_eq!(holds(&quota, NOW + READING_MS).len(), 1);
        assert!(holds(&quota, NOW + READING_MS + 1).is_empty());
        assert!(holds(&quota, NOW - 1).is_empty());
    }

    fn ledger() -> Result<(tempfile::TempDir, Journal)> {
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
        Joined::install_events(&db)?;
        Ok((dir, db))
    }

    #[test]
    fn ended_watches_cost_nothing() -> Result<()> {
        let (_dir, db) = ledger()?;
        let steps = |ended: u64| {
            db.write_with(|tx| {
                tx.execute_batch(
                    "INSERT OR IGNORE INTO service_sessions VALUES('n-a',x''),('n-b',x'')",
                )?;
                let mut add = tx.prepare(
                    "INSERT INTO agent_watches(call,caller,child,prompt,created_ms,state,notice) VALUES(?,'n-a','n-b','p',1,?,?)",
                )?;
                add.execute((format!("open-{ended}"), "open", "none"))?;
                for n in 0..ended {
                    add.execute((format!("{ended}-{n}"), "ended", "dropped"))?;
                }
                drop(add);
                let mut read = tx.prepare(WAITING)?;
                read.query_map(("n-a", 2), |_| Ok(()))?.for_each(drop);
                let steps = read.get_status(rusqlite::StatementStatus::VmStep);
                drop(read);
                tx.execute("DELETE FROM agent_watches", [])?;
                Ok(steps)
            })
        };
        assert_eq!(steps(0)?, steps(5000)?);
        Ok(())
    }

    #[test]
    fn a_limit_is_known_by_its_account_and_group() -> Result<()> {
        let (_dir, db) = ledger()?;
        let hold = |account: &str, group: Option<&str>| SupervisorHold {
            account: account.into(),
            provider: "antigravity".into(),
            group: group.map(Into::into),
            reason: String::new(),
            reset: Some(NOW + 9000),
        };
        db.write_with(|tx| {
            let told = BTreeMap::from([("gemini".to_owned(), NOW + 9000)]);
            beside::put(tx, &told_key("a"), &told)?;
            assert!(known(tx, &hold("a", Some("gemini")), NOW)?);
            assert!(known(tx, &hold("a", None), NOW)?);
            assert!(!known(tx, &hold("a", Some("claude_gpt")), NOW)?);
            assert!(!known(tx, &hold("a", Some("gemini")), NOW + 9000)?);
            assert!(!known(tx, &hold("b", Some("gemini")), NOW)?);
            Ok(())
        })
    }
}
