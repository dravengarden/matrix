//! Matrix skills are guidance. Only an existing person-owned parent with a
//! live gateway grant may load its own configuration. No code is evaluated.
use crate::preferences::*;
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_skill_config(
        owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,configs BLOB NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS service_skill_receipts(
        owner TEXT NOT NULL,operation TEXT NOT NULL,digest BLOB NOT NULL,PRIMARY KEY(owner,operation)) STRICT;
        CREATE TABLE IF NOT EXISTS service_skill_dataset(id TEXT PRIMARY KEY) STRICT;
        INSERT INTO service_skill_dataset SELECT lower(hex(randomblob(16))) WHERE NOT EXISTS(SELECT 1 FROM service_skill_dataset);")?;
    Ok(())
}

const SKILLS: [(&str, &str, &str, &str); 5] = [
    (
        "review",
        "review",
        "Review a specified change or design.",
        "Use the supplied scope. Follow the review tiers and skip categories. For a code review require both exact commit IDs and a clean isolated checkout. Report findings with paths, impact and tests. Never change the reviewed files.",
    ),
    (
        "prepare-delegation",
        "delegation",
        "Prepare a delegation plan.",
        "Identify the goal, dependencies, verification and acceptance criteria. Assign disjoint files to executors. Keep the configured decisions with the planner. Present the plan without starting any work.",
    ),
    (
        "dispatch-plan",
        "delegation",
        "Execute an approved delegation plan.",
        "Only dispatch an approved plan. Respect the executor list and parallel limit. Check each result and run the integrated tests. Keep responsibility for the final acceptance and report unresolved work.",
    ),
    (
        "perf",
        "review",
        "Diagnose performance with measured evidence.",
        "Reproduce the slow path with fixtures. Record the workload, timing distribution and resource use. Change one cause at a time, rerun the same measurements and report regressions.",
    ),
    (
        "upgrade",
        "delegation",
        "Audit and plan component upgrades.",
        "Check pinned versions and compatibility. Prepare a reversible update with tests and independent review. Do not deploy or access accounts without explicit authorization.",
    ),
];
const RULES: &str = "Explicit instructions take priority over defaults. Configuration is guidance only. Check calls help and the installed capabilities first. Use only authorized targets, never issue a second operation after an uncertain result, and never fall back to a paid or unapproved account.";

pub fn requested(code: &str) -> Option<&'static str> {
    SKILLS.iter().find_map(|(id, ..)| {
        ["matrix", "cowboy"]
            .iter()
            .any(|api| {
                let expr = format!("return await {api}.skills.load(\"{id}\")");
                code == expr || code == format!("{expr};")
            })
            .then_some(*id)
    })
}
pub fn directory() -> Directory {
    SKILLS
        .iter()
        .map(|(id, group, description, text)| {
            let skill_md = format!("# {id}\n\n{text}\n\n{RULES}\n");
            Skill {
                id: id.to_string(),
                config_group: group.to_string(),
                description: description.to_string(),
                digest: format!("sha256:{:x}", Sha256::digest(skill_md.as_bytes())),
                skill_md,
            }
        })
        .collect()
}
/// The tiers of the old system for the two providers that calls may use.
fn defaults() -> Result<Configs> {
    use super::call_presets::{HELIUM, NEON, NEON_XHIGH};
    let codex = json!({"provider":"codex","family":"default","effort":"default"});
    let [normal, extra, light] = [NEON, NEON_XHIGH, HELIUM]
        .map(|p| json!([codex, {"provider":"antigravity","family":p.model,"effort":p.effort}]));
    Ok(serde_json::from_value(json!({
      "review":{"tiers":{"routine":normal,"high":extra,"design":extra,"analysis":light},
        "quota_conserve_threshold_percent":20,"quota_conserve_tiers":{"routine":light},
        "avoid_same_family":false,"explicit_only":[],"availability_fallback_order":["antigravity","codex"],
        "rounds":{"high_max":3},"default_skip_categories":["docs","copy_or_minor_ui","test_only","exploratory"],
        "default_high_risk_areas":["networking_routing","deploy_activation_rollback","auth_access_credentials","schema_storage_migrations","destructive_deletion"]},
      "delegation":{"executors":{"simple":[codex],"standard":normal,"complex":extra},"explicit_only":[],
        "keep_in_planner":["visual_ui_ux_design","product_and_scope_decisions","human_in_loop_approvals_or_logins","final_integration_and_acceptance"],
        "quota_min_remaining_percent":1,"default_max_parallel":3,"availability_fallback":"switch_executor_then_planner","post_delivery_review":"off"}
    }))?)
}
fn unique<T: Eq>(items: &[T]) -> bool {
    items
        .iter()
        .enumerate()
        .all(|(n, v)| !items[..n].contains(v))
}
fn valid(c: &Configs) -> bool {
    let r = &c.review;
    let d = &c.delegation;
    let supported = |p: &str| matches!(p, "codex" | "antigravity");
    let check = |v: &Candidates, explicit: bool| {
        unique(v)
            && v.iter().all(|t| {
                supported(&t.provider)
                    && (super::route_review::candidate(t)
                        || (explicit && t.effort == "*" && t.family == "default"))
            })
    };
    let tier = |v: &Candidates, blocked: &Candidates| {
        !v.is_empty()
            && check(v, false)
            && v.iter()
                .all(|t| !blocked.iter().any(|b| b.provider == t.provider))
    };
    d.codex.as_ref().is_none_or(|v| {
        matches!(
            v.web_search.as_deref(),
            None | Some("live" | "cached" | "disabled")
        ) && matches!(
            v.service_tier.as_deref(),
            None | Some("default" | "fast" | "flex")
        ) && !(v.fast_mode == Some(true) && v.service_tier.as_deref() == Some("flex"))
    }) && check(&r.explicit_only, true)
        && check(&d.explicit_only, true)
        && [
            &r.tiers.routine,
            &r.tiers.high,
            &r.tiers.design,
            &r.tiers.analysis,
            &r.quota_conserve_tiers.routine,
        ]
        .into_iter()
        .all(|v| tier(v, &r.explicit_only))
        && [
            &d.executors.simple,
            &d.executors.standard,
            &d.executors.complex,
        ]
        .into_iter()
        .all(|v| tier(v, &d.explicit_only))
        && unique(&r.availability_fallback_order)
        && r.availability_fallback_order.iter().all(|s| supported(s))
        && unique(&r.default_skip_categories)
        && unique(&r.default_high_risk_areas)
        && unique(&d.keep_in_planner)
        && matches!(
            d.availability_fallback.as_str(),
            "switch_executor_then_planner" | "planner" | "stop"
        )
        && matches!(
            d.post_delivery_review.as_str(),
            "off" | "routine" | "high_risk"
        )
}
pub(crate) fn read(tx: &Transaction<'_>, owner: &str) -> Result<(u64, Configs)> {
    let row: Option<(u64, Vec<u8>)> = tx
        .query_row(
            "SELECT revision,configs FROM service_skill_config WHERE owner=?",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((rev, bytes)) = row else {
        return Ok((0, defaults()?));
    };
    let configs: Configs = serde_json::from_slice(&bytes)?;
    ensure!(
        (1..=100000).contains(&rev) && valid(&configs),
        "unreadable settings"
    );
    Ok((rev, configs))
}
fn dataset(tx: &Transaction<'_>, owner: &str) -> Result<String> {
    let id: String = tx.query_row("SELECT id FROM service_skill_dataset", [], |r| r.get(0))?;
    Ok(format!("{:x}", Sha256::digest(format!("{id}:{owner}"))))
}
pub(crate) fn snapshot(tx: &Transaction<'_>, owner: &str) -> Result<SkillRead> {
    let (revision, configs) = read(tx, owner)?;
    Ok(SkillRead {
        dataset: dataset(tx, owner)?,
        revision,
        configs,
        defaults: defaults()?,
        skills: directory(),
    })
}

pub(crate) fn write(
    tx: &Transaction<'_>,
    owner: &str,
    q: SkillWrite,
    recent: bool,
) -> Result<Option<&'static str>> {
    let hash = Sha256::digest(serde_json::to_vec(&q)?).to_vec();
    let prior: Option<Vec<u8>> = tx
        .query_row(
            "SELECT digest FROM service_skill_receipts WHERE owner=? AND operation=?",
            (owner, &q.operation),
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = prior {
        return Ok((old != hash).then_some("operation_conflict"));
    }
    if q.dataset != dataset(tx, owner)? {
        return Ok(Some("dataset_changed"));
    }
    let (rev, mut c) = read(tx, owner)?;
    if q.expected_revision != rev {
        return Ok(Some("revision_conflict"));
    }
    if rev >= 100000 {
        return Ok(Some("preference_limit"));
    }
    // Same narrowing rule as the portable owner document. A signed-in
    // person alone cannot confirm a change to review or routing authority.
    let mut permitted = c.clone();
    match (q.changes.review, q.changes.delegation) {
        (Some(r), None) => c.review = r,
        (None, Some(d)) => c.delegation = d,
        _ => return Ok(Some("one_group_required")),
    }
    if !valid(&c) {
        return Ok(Some("invalid_skill_config"));
    }
    permitted.review.rounds.high_max = permitted
        .review
        .rounds
        .high_max
        .min(c.review.rounds.high_max);
    permitted.delegation.default_max_parallel = permitted
        .delegation
        .default_max_parallel
        .min(c.delegation.default_max_parallel);
    if !recent && permitted != c {
        return Ok(Some("step_up_required"));
    }
    tx.execute("INSERT INTO service_skill_config VALUES(?,?,?) ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,configs=excluded.configs",(owner,rev+1,serde_json::to_vec(&c)?))?;
    tx.execute(
        "INSERT INTO service_skill_receipts VALUES(?,?,?)",
        (owner, q.operation, hash),
    )?;
    Ok(None)
}

pub(crate) fn group(skill: &Skill) -> &str {
    match skill.id.as_str() {
        "perf" | "upgrade" => &skill.id,
        _ => &skill.config_group,
    }
}
pub(crate) fn configuration(c: &Configs, group: &str) -> Option<Value> {
    Some(match group {
        "review" => json!(c.review),
        "delegation" => json!(c.delegation),
        "perf" => json!({"default_window":"24h","default_surface":"all","include_lab_checks":true}),
        "upgrade" => {
            json!({"default_mode":"dry_run_first","canary_strategy":"controller_host_first_then_registry","preserve_busy_workers":true,"include_session_drift":true})
        }
        _ => return None,
    })
}
pub(crate) fn uri(skill: &Skill) -> String {
    format!("skill://{}@{}/SKILL.md", skill.id, &skill.digest[7..19])
}
pub(crate) fn load(skill: &Skill, revision: u64, c: &Configs) -> Value {
    let id = &skill.id;
    let group = group(skill);
    json!({"id":id,"slash_command":format!("/matrix:{id}"),"legacy_slash_commands":[format!("/cowboy:{id}")],
 "skill_md":skill.skill_md,"digest":skill.digest,"uri":uri(skill),"config_group":group,"config":configuration(c,group),"config_revision":revision,"routing_source":"skills","migrated":true})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_literal_skill_reads() {
        assert_eq!(
            requested("return await matrix.skills.load(\"review\")"),
            Some("review")
        );
        assert_eq!(
            requested("return await cowboy.skills.load(\"perf\");"),
            Some("perf")
        );
        assert_eq!(
            requested("return await matrix.skills.load(\"review\",\"other\")"),
            None
        );
        assert_eq!(
            requested("return await matrix.skills.load(\"missing\")"),
            None
        );
    }
    #[test]
    fn codex_defaults_require_confirmation_and_survive_the_owner_read() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let page = snapshot(&tx, "owner")?;
        let mut d = page.configs.delegation;
        d.codex = Some(serde_json::from_value(
            json!({"goal_token_budget":100000,"web_search":"cached"}),
        )?);
        let mut q = SkillWrite {
            dataset: page.dataset,
            operation: "budget".into(),
            expected_revision: 0,
            changes: SkillPatch {
                review: None,
                delegation: Some(d.clone()),
            },
        };
        assert_eq!(
            write(&tx, "owner", q.clone(), false)?,
            Some("step_up_required")
        );
        q.changes
            .delegation
            .as_mut()
            .unwrap()
            .codex
            .as_mut()
            .unwrap()
            .web_search = Some("bad".into());
        assert_eq!(
            write(&tx, "owner", q.clone(), true)?,
            Some("invalid_skill_config")
        );
        q.changes.delegation = Some(d.clone());
        assert_eq!(write(&tx, "owner", q, true)?, None);
        assert_eq!(read(&tx, "owner")?.1.delegation, d);
        assert!(read(&tx, "other")?.1.delegation.codex.is_none());
        Ok(())
    }

    #[test]
    fn skill_changes_are_owner_bound_and_replay_safe() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let page = snapshot(&tx, "owner")?;
        assert!(valid(&page.configs));
        let runs = |tier: &Candidates| -> Vec<&str> {
            tier.iter()
                .filter_map(super::super::route_review::choice)
                .map(|p| p.id)
                .collect()
        };
        let executors = &page.configs.delegation.executors;
        assert_eq!(runs(&executors.simple), ["astra-6-3-medium"]);
        assert_eq!(
            runs(&executors.standard),
            ["astra-6-3-medium", "gemini-neon-high"]
        );
        assert_eq!(
            runs(&executors.complex),
            ["astra-6-3-medium", "gemini-neon-xhigh"]
        );
        let tiers = &page.configs.review.tiers;
        assert_eq!(
            runs(&tiers.routine),
            ["astra-6-3-medium", "gemini-neon-high"]
        );
        assert_eq!(runs(&tiers.high), ["astra-6-3-medium", "gemini-neon-xhigh"]);
        let mut review = page.configs.review;
        review.rounds.high_max = 2;
        let mut q = SkillWrite {
            dataset: page.dataset,
            operation: "first".into(),
            expected_revision: 0,
            changes: SkillPatch {
                review: Some(review),
                delegation: None,
            },
        };
        assert_eq!(
            write(&tx, "other", q.clone(), false)?,
            Some("dataset_changed")
        );
        assert_eq!(write(&tx, "owner", q.clone(), false)?, None);
        assert_eq!(write(&tx, "owner", q.clone(), false)?, None);
        assert_eq!(snapshot(&tx, "owner")?.revision, 1);
        assert_eq!(snapshot(&tx, "other")?.configs.review.rounds.high_max, 3);
        q.changes.review.as_mut().unwrap().tiers.high[0].provider = "claude-code".into();
        assert_eq!(
            write(&tx, "owner", q.clone(), false)?,
            Some("operation_conflict")
        );
        q.operation = "next".into();
        assert_eq!(
            write(&tx, "owner", q.clone(), false)?,
            Some("revision_conflict")
        );
        q.expected_revision = 1;
        assert_eq!(
            write(&tx, "owner", q.clone(), false)?,
            Some("invalid_skill_config")
        );
        q.changes.review = Some(snapshot(&tx, "owner")?.configs.review);
        q.changes.review.as_mut().unwrap().rounds.high_max = 3;
        assert_eq!(
            write(&tx, "owner", q.clone(), false)?,
            Some("step_up_required")
        );
        q.changes.review = None;
        let mut d = snapshot(&tx, "owner")?.configs.delegation;
        d.default_max_parallel = 2;
        q.changes.delegation = Some(d);
        assert_eq!(write(&tx, "owner", q.clone(), false)?, None);
        q.operation = "increase".into();
        q.expected_revision = 2;
        q.changes.delegation.as_mut().unwrap().default_max_parallel = 3;
        assert_eq!(
            write(&tx, "owner", q.clone(), false)?,
            Some("step_up_required")
        );
        assert_eq!(write(&tx, "owner", q, true)?, None);
        assert_eq!(snapshot(&tx, "owner")?.configs.review.rounds.high_max, 2);
        Ok(())
    }
}
