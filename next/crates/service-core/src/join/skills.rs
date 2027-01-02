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

/// The texts of the old Matrix, unchanged: the same bytes that the client
/// serves under skill:// (tools/check-isolation compares them).
const SKILLS: [(&str, &str, &str); 5] = [
    ("review", "review", include_str!("skills/review.md")),
    (
        "prepare-delegation",
        "delegation",
        include_str!("skills/prepare-delegation.md"),
    ),
    (
        "dispatch-plan",
        "delegation",
        include_str!("skills/dispatch-plan.md"),
    ),
    ("perf", "perf", include_str!("skills/perf.md")),
    ("upgrade", "upgrade", include_str!("skills/upgrade.md")),
];
/// The operations that those texts name and this Matrix does not have. A test
/// compares them with the operations it offers.
pub const GONE: &[&str] = &[
    "plugins.install",
    "plugins.machine_receipt",
    "plugins.operations",
    "plugins.recovery_assessment",
];
/// What else is different here. The only place for it: it goes beside the
/// text in skills.load and into help("skills").
pub(crate) fn here() -> String {
    format!(
        "skill_md is the text of the first Matrix, unchanged. Different in this one: \
(1) Providers are codex and antigravity. Claude, its presets and Fable cannot be called, reviewed with or delegated to, and there is no claude-code plugin. \
(2) routing_source is always skills. \
(3) For a review, give only the keys that help(\"review\") declares; root, base, task and files are refused where it does not name them. \
(4) These operations are not here, and help of each says why: {}. \
(5) `cowboy operator`, docs/upgrades/README.md and `just check-compact` belong to the first Matrix: never use them to change or release this one. Its releases are described in next/overlay/README.md and next/release/README.md of the matrix repository.",
        GONE.join(", ")
    )
}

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
        .map(|(id, group, text)| Skill {
            id: id.to_string(),
            config_group: group.to_string(),
            description: described(text).to_string(),
            digest: format!("sha256:{:x}", Sha256::digest(text.as_bytes())),
            skill_md: text.to_string(),
        })
        .collect()
}
fn described(text: &str) -> &str {
    text.lines()
        .find_map(|line| line.strip_prefix("description: "))
        .unwrap_or_default()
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
    let group = &skill.config_group;
    json!({"id":id,"slash_command":format!("/matrix:{id}"),"legacy_slash_commands":[format!("/cowboy:{id}")],
 "skill_md":skill.skill_md,"digest":skill.digest,"uri":uri(skill),"config_group":group,"config":configuration(c,group),"config_revision":revision,"routing_source":"skills","migrated":true,"here":here()})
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
