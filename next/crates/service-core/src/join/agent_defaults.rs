//! A person's call defaults can only narrow the installed gateway policy.
//! Admission and the budget increment share the call receipt transaction.
use super::calls::ToolLimit;
use crate::preferences::{AgentPolicy, CallDefaults};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    super::session_tools::install(tx)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_agent_defaults(
      owner TEXT NOT NULL,provider TEXT NOT NULL,policy BLOB NOT NULL,PRIMARY KEY(owner,provider)) STRICT;
      CREATE TABLE IF NOT EXISTS service_agent_budget(
      session TEXT PRIMARY KEY,attempt TEXT NOT NULL,used INTEGER NOT NULL) STRICT;")?;
    Ok(())
}

/// Whom an agent may call, and whose sessions may call.
pub(crate) fn supported(provider: &str) -> bool {
    matches!(provider, "codex" | "antigravity" | "claude-code")
}

/// Claude is called only after a person chose it as a target.
const USUAL: [&str; 2] = ["codex", "antigravity"];

fn valid(s: &CallDefaults) -> bool {
    super::route_review::valid(s)
        && (1..=3).contains(&s.concurrent)
        && matches!(s.per_turn, 4 | 8 | 16 | 32 | 64 | 128)
        && s.targets.len() <= 3
        && s.targets.iter().all(|v| supported(v))
        && (s.targets.iter().enumerate()).all(|(n, v)| !s.targets[..n].contains(v))
        && (s.preferred == "auto" || s.targets.contains(&s.preferred))
}

pub(crate) fn read(tx: &Transaction<'_>, owner: &str, provider: &str) -> Result<AgentPolicy> {
    let bytes: Option<Vec<u8>> = tx
        .query_row(
            "SELECT policy FROM service_agent_defaults WHERE owner=? AND provider=?",
            (owner, provider),
            |r| r.get(0),
        )
        .optional()?;
    let Some(bytes) = bytes else {
        return Ok(AgentPolicy {
            memory_tools: None,
            memory_recall: None,
            provider: provider.into(),
            revision: 0,
            settings: None,
        });
    };
    let row: AgentPolicy = serde_json::from_slice(&bytes)?;
    ensure!(
        row.provider == provider
            && (1..=9007199254740991).contains(&row.revision)
            && row.settings.as_ref().is_none_or(valid),
        "invalid defaults"
    );
    Ok(row)
}

/// Why the defaults stay as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Only this one is repaired by signing in again.
    Recent,
    Stale,
    Invalid,
}

pub(crate) fn change(
    tx: &Transaction<'_>,
    memory: &super::memory::Defaults,
    owner: &str,
    mut row: AgentPolicy,
    open: u32,
    offered: &[&str],
    recent: bool,
) -> Result<std::result::Result<AgentPolicy, Refused>> {
    ensure!(supported(&row.provider), "invalid provider");
    let usual = || offered.iter().filter(|p| USUAL.contains(*p));
    let before = memory.read(tx, owner, &row.provider)?;
    // A reset brings back the operator's values, so it can widen too.
    let after = memory.fill(owner, row.clone());
    // A fresh sign-in helps with neither of these, so they are said first.
    if before.revision != row.revision {
        return Ok(Err(Refused::Stale));
    }
    if row
        .settings
        .as_ref()
        .is_some_and(|s| !valid(s) || s.concurrent > u64::from(open))
        || row.revision >= 9007199254740991
    {
        return Ok(Err(Refused::Invalid));
    }
    if !recent
        && ((after.memory_tools == Some(true) && before.memory_tools != Some(true))
            || (after.memory_recall == Some(true) && before.memory_recall != Some(true)))
    {
        return Ok(Err(Refused::Recent));
    }
    // Unconfirmed edits may only turn calls off or reduce a limit. Match
    // the existing defaults document under the same CAS as the write.
    let default = CallDefaults {
        codex_preset: None,
        antigravity_preset: None,
        claude_preset: None,
        enabled: true,
        targets: usual().map(|s| (*s).to_owned()).collect(),
        preferred: "auto".into(),
        concurrent: open.into(),
        per_turn: 32,
    };
    let prior = before.settings.as_ref().unwrap_or(&default);
    let next = row.settings.as_ref().unwrap_or(&default);
    if !recent
        && ((next.enabled && !prior.enabled)
            || next.codex_preset != prior.codex_preset
            || next.antigravity_preset != prior.antigravity_preset
            || next.claude_preset != prior.claude_preset
            || next.preferred != prior.preferred
            || next.targets != prior.targets
            || next.concurrent > prior.concurrent
            || next.per_turn > prior.per_turn
            || (row.settings.is_none() && before.settings.is_some() && usual().count() != 2))
    {
        return Ok(Err(Refused::Recent));
    }
    let own = read(tx, owner, &row.provider)?;
    (row.memory_tools, row.memory_recall) = memory.chosen(
        owner,
        &row.provider,
        (own.memory_tools, own.memory_recall),
        (row.memory_tools, row.memory_recall),
    );
    row.revision += 1;
    tx.execute("INSERT INTO service_agent_defaults VALUES(?,?,?) ON CONFLICT(owner,provider) DO UPDATE SET policy=excluded.policy",(owner,&row.provider,serde_json::to_vec(&row)?))?;
    Ok(Ok(memory.fill(owner, row)))
}

pub(crate) fn effective(
    tx: &Transaction<'_>,
    owner: &str,
    provider: &str,
    open: u32,
) -> Result<Value> {
    let s = read(tx, owner, provider)?
        .settings
        .unwrap_or_else(|| CallDefaults {
            codex_preset: None,
            antigravity_preset: None,
            claude_preset: None,
            enabled: true,
            targets: USUAL.map(Into::into).into(),
            preferred: "auto".into(),
            concurrent: open.into(),
            per_turn: 32,
        });
    Ok(
        json!({"schema":1,"memory":{"tools":false,"recall":false},"calls":{
            "enabled":s.enabled && open>0,"default":s.preferred,"max_concurrent":s.concurrent.min(open.into()),
            "targets":s.targets.iter().map(|agent|json!({"agent":agent})).collect::<Vec<_>>(),
            "self_calls":s.targets.iter().any(|p|p==provider),"max_per_turn":s.per_turn.min(32)
        }}),
    )
}

/// What the owner lets this caller do, which its own session can only narrow.
fn granted(
    tx: &Transaction<'_>,
    owner: &str,
    provider: &str,
    caller: &str,
    open: u32,
) -> Result<Value> {
    let mut settings = effective(tx, owner, provider, open)?;
    super::session_tools::narrow(tx, caller, provider, &mut settings["calls"])?;
    Ok(settings["calls"].take())
}

fn ticked(calls: &Value, target: &str) -> bool {
    calls["enabled"] == true
        && calls["targets"]
            .as_array()
            .is_some_and(|a| a.iter().any(|t| t["agent"] == target))
}

/// The providers with which a session may begin another one. A call is asked
/// the same.
pub(super) struct Begins(Value);
impl Begins {
    /// A caller without an owner or settings has the usual targets.
    pub(super) fn read(
        tx: &Transaction<'_>,
        owner: Option<&str>,
        provider: &str,
        caller: &str,
    ) -> Result<Self> {
        granted(tx, owner.unwrap_or_default(), provider, caller, 1).map(Self)
    }
    /// A provider that nobody can tick is not asked about.
    pub(super) fn with(&self, target: &str) -> bool {
        !supported(target) || ticked(&self.0, target)
    }
}

pub(super) fn admit(
    tx: &Transaction<'_>,
    owner: &str,
    provider: &str,
    caller: &str,
    target: &str,
    open: u32,
) -> Result<()> {
    let calls = granted(tx, owner, provider, caller, open)?;
    ensure!(
        supported(provider) && supported(target) && ticked(&calls, target),
        ToolLimit("target disabled")
    );
    let active: u64 = tx.query_row(
        "SELECT count(*) FROM agent_calls WHERE caller=? AND state='open'",
        [caller],
        |r| r.get(0),
    )?;
    ensure!(
        Some(active) < calls["max_concurrent"].as_u64(),
        ToolLimit("call limit")
    );
    // Only a delivered human prompt opens another budget. A queued prompt,
    // agent notice or restart must not replenish it.
    let attempt:String=tx.query_row("SELECT b.attempt FROM service_begin b JOIN service_ops o USING(session,attempt)
      WHERE b.session=? AND o.principal=? AND o.id NOT GLOB 'command:notice:*' ORDER BY b.rowid DESC LIMIT 1",
      (caller,serde_json::to_vec(&super::Principal::Person(owner.into()))?),|r|r.get(0)).optional()?.unwrap_or_default();
    let limit = calls["max_per_turn"].as_u64().unwrap_or(0);
    if tx.execute(
        "INSERT INTO service_agent_budget VALUES(?,?,1) ON CONFLICT(session) DO UPDATE SET
      attempt=excluded.attempt,used=CASE WHEN attempt=excluded.attempt THEN used+1 ELSE 1 END
      WHERE attempt<>excluded.attempt OR used<?",
        (caller, attempt, limit),
    )? != 1
    {
        let used = tx.query_row(
            "SELECT used FROM service_agent_budget WHERE session=?",
            [caller],
            |r| r.get(0),
        )?;
        return Err(anyhow::Error::new(ToolLimit("turn limit"))
            .context(super::calls::managed::TurnLimit { limit, used }));
    }
    Ok(())
}

impl super::Joined {
    // Only guidance for a caller that already has gateway access. An
    // explicit provider is still required and rechecked at commit.
    pub fn preferred_target(&self, session: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            let Some(reg) = Self::registration_in(tx, session)? else {
                return Ok(None);
            };
            let super::Principal::Person(owner) = reg.owner else {
                return Ok(None);
            };
            let mut settings = effective(tx, &owner, &reg.provider, 1)?;
            super::session_tools::narrow(tx, session, &reg.provider, &mut settings["calls"])?;
            let c = &settings["calls"];
            Ok(c["default"]
                .as_str()
                .filter(|s| c["enabled"] == true && *s != "auto")
                .map(str::to_owned))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_revision_and_atomic_turn_budget() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let none = super::super::memory::Defaults::default();
        tx.execute_batch(
            "CREATE TABLE agent_calls(caller,state);
            CREATE TABLE service_begin(session,attempt);
            CREATE TABLE service_ops(session,attempt,principal,id);",
        )?;
        tx.execute_batch("CREATE TABLE service_sessions(session, registration);")?;
        let blocked = || -> Result<Vec<String>> {
            Ok(tx
                .prepare(include_str!("agent_rollback.sql"))?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        };
        let mut row = read(&tx, "owner", "codex")?;
        row.settings = Some(CallDefaults {
            codex_preset: None,
            antigravity_preset: None,
            claude_preset: None,
            enabled: true,
            targets: vec!["antigravity".into()],
            preferred: "auto".into(),
            concurrent: 1,
            per_turn: 4,
        });
        assert!(change(&tx, &none, "owner", row.clone(), 2, &["antigravity"], false)?.is_ok());
        assert!(
            change(&tx, &none, "owner", row, 2, &["antigravity"], false)? == Err(Refused::Stale)
        );
        assert_eq!(blocked()?, ["provider codex"]);
        for name in ["owner", "other"] {
            tx.execute(
                "INSERT INTO service_sessions VALUES(?,?)",
                (
                    name,
                    serde_json::to_vec(&json!({"owner":{"Person":name},"provider":"codex"}))?,
                ),
            )?;
        }
        assert_eq!(blocked()?, ["owner"]);
        assert_eq!(read(&tx, "other", "codex")?.revision, 0);
        let ask = |target| admit(&tx, "owner", "codex", "s", target, 2);
        assert!(ask("codex").unwrap_err().is::<ToolLimit>());
        assert!(ask("claude-code").is_err());
        tx.execute("INSERT INTO agent_calls VALUES('s','open')", [])?;
        assert!(ask("antigravity").unwrap_err().is::<ToolLimit>());
        tx.execute("UPDATE agent_calls SET state='finished'", [])?;
        tx.execute("INSERT INTO service_session_tools VALUES(?,?)",("s",json!({"session":"s","provider":"codex","base":1,"revision":1,"rules":{"enabled":false}}).to_string()))?;
        assert!(ask("antigravity").unwrap_err().is::<ToolLimit>());
        tx.execute("DELETE FROM service_session_tools", [])?;
        for _ in 0..4 {
            ask("antigravity")?
        }
        assert!(ask("antigravity").unwrap_err().is::<ToolLimit>());
        tx.execute(
            "INSERT INTO service_ops VALUES('s','next',?,'command:x')",
            [serde_json::to_vec(&super::super::Principal::Person(
                "owner".into(),
            ))?],
        )?;
        assert!(ask("antigravity").unwrap_err().is::<ToolLimit>());
        tx.execute("INSERT INTO service_begin VALUES('s','next')", [])?;
        ask("antigravity")?;
        let mut reset = read(&tx, "owner", "codex")?;
        reset.settings.as_mut().unwrap().per_turn = 8;
        assert!(
            change(
                &tx,
                &none,
                "owner",
                reset.clone(),
                2,
                &["antigravity"],
                false
            )? == Err(Refused::Recent)
        );
        reset.settings = None;
        assert!(
            change(
                &tx,
                &none,
                "owner",
                reset.clone(),
                2,
                &["antigravity"],
                false
            )? == Err(Refused::Recent)
        );
        assert_eq!(blocked()?, ["owner"]);
        assert!(ask("codex").unwrap_err().is::<ToolLimit>());
        assert!(change(&tx, &none, "owner", reset, 2, &["antigravity"], true)?.is_ok());
        assert!(blocked()?.is_empty());
        let mut policy = read(&tx, "owner", "codex")?;
        policy.memory_tools = Some(true);
        assert!(
            change(
                &tx,
                &none,
                "owner",
                policy.clone(),
                2,
                &["antigravity"],
                false
            )? == Err(Refused::Recent)
        );
        let mut policy = change(&tx, &none, "owner", policy, 2, &["antigravity"], true)?.unwrap();
        assert_eq!(blocked()?, ["owner"]);
        policy.memory_tools = Some(false);
        assert!(change(&tx, &none, "owner", policy, 2, &["antigravity"], false)?.is_ok());
        let mut policy = read(&tx, "owner", "codex")?;
        let wide = |mut p: AgentPolicy| {
            p.memory_tools = Some(true);
            p
        };
        // Old or impossible edits do not send a person to sign in.
        policy.revision += 1;
        for recent in [false, true] {
            let edit = change(
                &tx,
                &none,
                "owner",
                wide(policy.clone()),
                2,
                &["antigravity"],
                recent,
            )?;
            assert_eq!(edit.err(), Some(Refused::Stale));
        }
        policy.revision -= 1;
        let mut much = wide(policy.clone());
        much.settings = Some(CallDefaults {
            codex_preset: None,
            antigravity_preset: None,
            claude_preset: None,
            enabled: true,
            targets: vec!["antigravity".into()],
            preferred: "auto".into(),
            concurrent: 3,
            per_turn: 8,
        });
        for recent in [false, true] {
            let edit = change(
                &tx,
                &none,
                "owner",
                much.clone(),
                2,
                &["antigravity"],
                recent,
            )?;
            assert_eq!(edit.err(), Some(Refused::Invalid));
        }
        Ok(())
    }
}
