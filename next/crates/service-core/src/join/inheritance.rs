//! Session creation has one boundary for permissions. Optional preferences
//! (including inherit=false) cannot opt out of a source's restrictions.
use super::*;
use crate::preferences::{SessionPolicy, SessionRules};
use rusqlite::Transaction;
use std::collections::BTreeSet;

impl Joined {
    pub(super) fn inherit_limits(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        i: &Intake,
    ) -> Result<()> {
        let mut parents: BTreeSet<_> = i.sources.iter().collect();
        // A replacement may deliberately omit its own history.
        if let Some(order) = &i.fork {
            parents.insert(&order.q.source);
        }
        // A standalone agent principal need not name a local session. Managed
        // calls always have a durable parent and must fail if it disappears.
        if let Principal::Agent(parent) = &i.caller
            && (i.call.is_some() || Self::registration_in(tx, parent)?.is_some())
        {
            parents.insert(parent);
        }
        let provider = &i.registration.provider;
        let mut rules = empty();
        for parent in parents {
            let source = Self::registration_in(tx, parent)?.context("source unavailable")?;
            self.limit_mode(
                tx,
                session,
                &i.registration,
                &Principal::Agent(parent.clone()),
            )?;
            let policy = session_tools::stored(tx, parent)?;
            ensure!(
                policy
                    .as_ref()
                    .is_none_or(|p| p.provider == source.provider),
                "source provider changed"
            );
            let mut from = policy.and_then(|p| p.rules).unwrap_or_else(empty);
            if source.provider != *provider
                && let Principal::Person(owner) = &source.owner
            {
                // Defaults follow the provider. Keep the source's denials even
                // if the destination provider has a more permissive default.
                let base = self.agent_defaults(tx, owner, &source.provider)?;
                let dest = self.agent_defaults(tx, owner, provider)?;
                if from.memory_tools.or(base.memory_tools) != Some(true)
                    && dest.memory_tools == Some(true)
                {
                    from.memory_tools = Some(false);
                }
                if from.memory_recall.or(base.memory_recall) != Some(true)
                    && dest.memory_recall == Some(true)
                {
                    from.memory_recall = Some(false);
                }
                if let Some(c) = base.settings {
                    // There is no session-level concurrency override.
                    if !c.enabled
                        || c.concurrent < dest.settings.as_ref().map_or(3, |d| d.concurrent)
                    {
                        from.enabled = Some(false);
                    }
                    intersect(&mut from.targets, c.targets);
                    cap(&mut from.per_turn, c.per_turn);
                } else if dest.settings.is_some_and(|d| d.per_turn > 8) {
                    cap(&mut from.per_turn, 8);
                }
                if from.self_calls == Some(false) {
                    intersect(
                        &mut from.targets,
                        ["codex", "antigravity", "claude-code"]
                            .into_iter()
                            .filter(|p| *p != source.provider)
                            .map(str::to_owned)
                            .collect(),
                    );
                }
            }
            merge(&mut rules, from)?;
        }
        // An executor can turn recall off, never lift an inherited restriction.
        if i.registration
            .delegation
            .as_ref()
            .and_then(|d| d.launch.as_ref())
            .and_then(|l| l.codex.as_ref())
            .and_then(|c| c.memory_recall)
            == Some(false)
        {
            rules.memory_recall = Some(false);
        }
        save_rules(
            tx,
            session,
            provider,
            rules,
            i.call.as_ref().and_then(|call| call.preset),
        )
    }
}

fn save_rules(
    tx: &Transaction<'_>,
    session: &str,
    provider: &str,
    mut rules: SessionRules,
    preset: Option<call_presets::Preset>,
) -> Result<()> {
    // Freeze the admitted choice on the child only. A later edit to
    // the parent's defaults cannot redirect a queued start or resume.
    if let Some(preset) = preset {
        let slot = match provider {
            "codex" => &mut rules.codex_preset,
            "antigravity" => &mut rules.antigravity_preset,
            "claude-code" => &mut rules.claude_preset,
            _ => bail!(calls::PresetDenied),
        };
        ensure!(
            preset.restricted() || slot.as_deref().is_none_or(|id| id == preset.id),
            calls::PresetDenied
        );
        *slot = Some(preset.id.into());
        rules
            .targets
            .get_or_insert_with(|| vec![provider.to_owned()]);
    }
    if rules != empty() {
        let row = SessionPolicy {
            session: session.into(),
            provider: provider.to_owned(),
            base: 0,
            revision: 1,
            rules: Some(rules),
        };
        tx.execute(
            "INSERT INTO service_session_tools(session,policy) VALUES(?,?)",
            (session, serde_json::to_string(&row)?),
        )?;
    }
    Ok(())
}

// Exhaustive on purpose. Every new session choice needs an inheritance rule.
fn empty() -> SessionRules {
    SessionRules {
        enabled: None,
        self_calls: None,
        targets: None,
        per_turn: None,
        memory_tools: None,
        memory_recall: None,
        preferred: None,
        codex_preset: None,
        antigravity_preset: None,
        claude_preset: None,
    }
}
fn cap(limit: &mut Option<u64>, v: u64) {
    *limit = Some(limit.map_or(v, |old| old.min(v)));
}
fn intersect(list: &mut Option<Vec<String>>, targets: Vec<String>) {
    match list {
        Some(old) => old.retain(|v| targets.contains(v)),
        None => *list = Some(targets),
    }
}
fn merge(out: &mut SessionRules, from: SessionRules) -> Result<()> {
    let SessionRules {
        enabled,
        self_calls,
        targets,
        per_turn,
        memory_tools,
        memory_recall,
        preferred,
        codex_preset,
        antigravity_preset,
        claude_preset,
    } = from;
    for (current, source) in [
        (&mut out.enabled, enabled),
        (&mut out.self_calls, self_calls),
        (&mut out.memory_tools, memory_tools),
        (&mut out.memory_recall, memory_recall),
    ] {
        if source == Some(false) {
            *current = Some(false);
        }
    }
    if let Some(n) = per_turn {
        cap(&mut out.per_turn, n);
    }
    if let Some(ts) = targets {
        intersect(&mut out.targets, ts);
    }
    let allowed = |provider: &str| {
        out.targets
            .as_ref()
            .is_none_or(|list| list.iter().any(|v| v == provider))
    };
    for (provider, dst, src) in [
        ("codex", &mut out.codex_preset, codex_preset),
        (
            "antigravity",
            &mut out.antigravity_preset,
            antigravity_preset,
        ),
        ("claude-code", &mut out.claude_preset, claude_preset),
    ] {
        if !allowed(provider) {
            *dst = None;
        } else if let Some(p) = src {
            ensure!(
                dst.as_ref().is_none_or(|old| old == &p),
                "not accepted: incompatible source presets"
            );
            *dst = Some(p);
        }
    }
    out.preferred = out
        .preferred
        .take()
        .or(preferred)
        .filter(|v| v == "auto" || allowed(v));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_sources_intersect_targets_and_never_import_an_enable() -> Result<()> {
        let mut out = empty();
        for input in [
            json!({"targets":["codex","antigravity"],"preferred":"codex","codex_preset":"astra-6-3-medium","memory_tools":true,"memory_recall":false,"per_turn":8}),
            json!({"targets":["antigravity"],"self_calls":false,"per_turn":4,"memory_recall":true}),
            json!({"targets":["codex"],"enabled":false,"per_turn":16}),
        ] {
            merge(&mut out, serde_json::from_value(input)?)?;
        }
        assert_eq!(
            serde_json::to_value(out)?,
            json!({"targets":[],"self_calls":false,"enabled":false,"memory_recall":false,"per_turn":4})
        );
        Ok(())
    }

    #[test]
    fn every_task_and_review_preset_agrees_with_its_saved_options() -> Result<()> {
        use call_presets::{MEDIUM, NEON, Policy, presets};
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        agent_defaults::install(&tx)?;
        options::install(&tx)?;
        tx.execute_batch(
            "CREATE TABLE agent_call_models(session TEXT PRIMARY KEY,preset TEXT);
            CREATE TABLE service_sessions(session TEXT,registration BLOB);",
        )?;
        for (provider, default) in [("codex", MEDIUM), ("antigravity", NEON)] {
            let reg = json!({"owner":{"Agent":"n-parent"},"provider":provider,"digest":"d","creation":"one"});
            tx.execute("DELETE FROM service_sessions", [])?;
            tx.execute(
                "INSERT INTO service_sessions VALUES('n-child',?)",
                [serde_json::to_vec(&reg)?],
            )?;
            let choices = || presets(provider).iter().copied().map(Some).chain([None]);
            let key = format!("{provider}_preset");
            for global in choices() {
                let mut settings = json!({"enabled":true,"targets":[provider],"preferred":"auto","per_turn":4,"concurrent":1});
                if let Some(p) = global {
                    settings[&key] = json!(p.id);
                }
                let policy = json!({"provider":"codex","revision":1,"settings":settings});
                tx.execute(
                    "INSERT OR REPLACE INTO service_agent_defaults VALUES('person','codex',?)",
                    [serde_json::to_vec(&policy)?],
                )?;
                for local in choices() {
                    tx.execute(
                        "DELETE FROM service_session_tools WHERE session='n-parent'",
                        [],
                    )?;
                    let mut rules = json!({"targets":[provider]});
                    if let Some(p) = local {
                        rules[&key] = json!(p.id);
                    }
                    let rules: SessionRules = serde_json::from_value(rules)?;
                    save_rules(&tx, "n-parent", "codex", rules.clone(), None)?;
                    for review in choices() {
                        let select = Policy {
                            review,
                            named: None,
                            tiers: true,
                            options: true,
                        };
                        let expected = local.or(global).or(review).unwrap_or(default);
                        for explicit in choices() {
                            let result = select.requested(
                                &tx,
                                "n-parent",
                                "person",
                                "codex",
                                provider,
                                explicit.map(|p| p.id),
                            );
                            if explicit.is_some_and(|p| p != expected) {
                                assert!(result.is_err());
                                continue;
                            }
                            let chosen = result?.context("no preset")?;
                            tx.execute(
                                "DELETE FROM service_session_tools WHERE session='n-child'",
                                [],
                            )?;
                            tx.execute("DELETE FROM service_options", [])?;
                            save_rules(&tx, "n-child", provider, rules.clone(), Some(chosen))?;
                            tx.execute(
                                "INSERT OR REPLACE INTO agent_call_models VALUES('n-child',?)",
                                [chosen.id],
                            )?;
                            let mut map = serde_json::Map::new();
                            chosen.apply(&mut map);
                            options::create(&tx, "n-child", &map)?;
                            assert!(
                                call_presets::read(&tx, "n-child", provider)? == Some(expected)
                            );
                            let start = options::launch_options(&tx, "n-child")?;
                            assert_eq!(start["model"], expected.model);
                            assert_eq!(start[expected.key], expected.effort);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
