//! Compare the entire portable state on every capture start. No Git reads
//! participate in deciding which owner values to preserve.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;
type Index = BTreeMap<(String, String, String), String>;
fn index(rows: Vec<(String, String)>) -> Result<Index> {
    let mut out = Index::new();
    for (owner, raw) in rows {
        let doc: Value = serde_json::from_str(&raw)?;
        let key = (
            owner,
            doc["kind"].as_str().context("kind")?.into(),
            doc["id"].as_str().context("id")?.into(),
        );
        if doc["deleted"] == true {
            out.remove(&key);
        } else {
            out.insert(key, raw);
        }
    }
    Ok(out)
}
/// The preferences of browsers that `rows` leave, by owner and ID.
pub(in crate::store) fn notifications(
    rows: Vec<(String, String)>,
) -> Result<BTreeMap<(String, String), String>> {
    let all = index(rows)?.into_iter();
    Ok(all
        .filter(|((_, kind, _), _)| kind == "notifications")
        .map(|((owner, _, id), raw)| ((owner, id), raw))
        .collect())
}
use crate::store::policy_profiles::{
    pins::Bound,
    registry::{Resource, resource_document},
};

#[derive(sqlx::FromRow)]
pub(super) struct RegistryHead {
    owner_user_id: String,
    id: String,
    revision: i64,
    archived: bool,
    payload: String,
    digest: String,
    schema_version: i64,
    automation: Option<String>,
}
impl RegistryHead {
    pub(super) fn document(
        self,
        table: &str,
        derived: &mut std::collections::BTreeSet<(String, String)>,
    ) -> Result<Option<(String, String)>> {
        let (version, r): (u8, Resource) = serde_json::from_str(&self.payload)?;
        ensure!(
            version == 1
                && self.schema_version == 1
                && r.table().0 == table
                && r.payload()? == (self.digest, self.payload),
            "invalid registry head"
        );
        // Defaults and legacy session grants have separate projections.
        if !matches!(
            r,
            Resource::Skill(_) | Resource::Mcp(_) | Resource::Profile(_)
        ) {
            return Ok(None);
        }
        let doc = resource_document(&self.id, self.revision, self.archived, &r)?;
        let pair = (self.owner_user_id, doc);
        if self.revision == 1 && !self.archived {
            use crate::store::policy_profiles::{catalog, registry};
            let auto = self
                .automation
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            if catalog::is_catalog_seed(&pair.0, &self.id, &r)?
                || auto.is_some_and(|d| registry::projection(&d).contains(&r))
            {
                derived.insert(pair.clone());
            }
        }
        Ok(Some(pair))
    }
}

// The previous projection contained only these fields. Require equality of
// every old field and proof that the added fields are a valid Agent projection.
fn upgraded(old: &str, new: &str) -> Result<bool> {
    let previous: Value = serde_json::from_str(old)?;
    let mut next: Value = serde_json::from_str(new)?;
    let Some(fields) = next["fields"].as_object_mut() else {
        return Ok(false);
    };
    let Some(bindings) = fields.remove("bindings") else {
        return Ok(false);
    };
    let pins: Vec<Bound> = serde_json::from_value(bindings)?;
    let Some(limit) = fields.remove("concurrency").and_then(|n| n.as_u64()) else {
        return Ok(false);
    };
    let Some(mcp) = fields.remove("mcp_bindings") else {
        return Ok(false);
    };
    if previous != next || limit == 0 || pins.is_empty() {
        return Ok(false);
    }
    let names = |v: &Value| serde_json::from_value::<std::collections::BTreeSet<String>>(v.clone());
    let mut skills = names(&next["fields"]["skills"])?
        .into_iter()
        .map(|name| {
            crate::store::preferences::skills::catalog::get(&name)
                .map_or(name, |entry| entry.id.to_owned())
        })
        .collect::<std::collections::BTreeSet<_>>();
    let mut servers = names(&mcp)?;
    let tools = names(&next["fields"]["tools"])?;
    let mut profile = false;
    for b in pins {
        if b.selection.constraints.is_some() {
            return Ok(false);
        }
        let equivalent = match b.definition {
            Resource::Profile(p) => {
                if profile {
                    return Ok(false);
                }
                profile = true;
                p == crate::store::policy_profiles::EffectivePolicy {
                    tools: (!tools.is_empty()).then(|| tools.clone()),
                    concurrency: Some(u32::try_from(limit)?),
                    ..Default::default()
                }
            }
            Resource::Skill(s) => skills.remove(&s.catalog_id),
            Resource::CatalogRef(id) => skills.remove(&id),
            Resource::McpRef(name) => servers.remove(&name),
            _ => false,
        };
        if !equivalent {
            return Ok(false);
        }
    }
    Ok(profile && skills.is_empty() && servers.is_empty())
}

// Auto-profile revisions are journaled atomically in their Agent document.
// Accept only the exact embedded revision and definition as evidence.
fn embedded(history: &[(String, String)]) -> Result<std::collections::BTreeSet<(String, String)>> {
    let mut result = std::collections::BTreeSet::new();
    for (owner, raw) in history {
        let doc: Value = serde_json::from_str(raw)?;
        if doc["kind"] == "agents"
            && let Some(pins) = doc["fields"].get("bindings")
        {
            for b in serde_json::from_value::<Vec<Bound>>(pins.clone())? {
                if matches!(
                    b.definition,
                    Resource::Skill(_) | Resource::Mcp(_) | Resource::Profile(_)
                ) {
                    result.insert((
                        owner.clone(),
                        resource_document(
                            &b.selection.id,
                            b.selection.revision,
                            false,
                            &b.definition,
                        )?,
                    ));
                }
            }
        }
    }
    Ok(result)
}

pub(super) fn changes(
    history: Vec<(String, String)>,
    documents: Vec<(String, String)>,
    derived: &std::collections::BTreeSet<(String, String)>,
    authorized: bool,
) -> Result<Vec<(String, String)>> {
    let pins = embedded(&history)?;
    let mut previous = index(history)?;
    let audited = previous
        .keys()
        .filter(|(_, kind, _)| kind == "resources")
        .map(|(owner, _, _)| owner.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut changes = Vec::new();
    for (key, raw) in index(documents)? {
        let old = previous.remove(&key);
        // As values: two writers of a kind may order the fields differently.
        if let Some(old) = &old
            && (*old == raw
                || serde_json::from_str::<Value>(old)? == serde_json::from_str::<Value>(&raw)?)
        {
            continue;
        }
        let projection = (key.0, raw);
        if !authorized {
            let migration = match (key.1.as_str(), old) {
                ("agents", Some(previous)) => upgraded(&previous, &projection.1)?,
                ("resources", None) => {
                    !audited.contains(&projection.0)
                        || pins.contains(&projection)
                        || derived.contains(&projection)
                }
                _ => false,
            };
            ensure!(
                migration,
                "capture_gap: verify owner state and explicitly reconcile"
            );
        }
        changes.push(projection);
    }
    ensure!(
        authorized || previous.is_empty(),
        "capture_gap: missing owner state"
    );
    for ((owner, kind, id), _) in previous {
        changes.push((owner, super::tombstone(&kind, &id)));
    }
    Ok(changes)
}
pub(super) fn defaults(
    settings: Vec<(String, Value)>,
    owner: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let settings: BTreeMap<_, _> = settings.into_iter().collect();
    let mut out = Vec::new();
    let agents = settings
        .keys()
        .filter_map(|key| key.split_once(':').map(|(_, id)| id))
        .collect::<std::collections::BTreeSet<_>>();
    for agent in agents {
        let values =
            super::defaults::keys(agent).map(|k| settings.get(&k).cloned().unwrap_or_default());
        let owner = owner
            .filter(|id| !id.is_empty())
            .context("explicit defaults owner required for existing settings")?;
        out.push((
            owner.into(),
            super::defaults::document(agent, &super::defaults::effective(agent, values)?),
        ));
    }
    Ok(out)
}
#[test]
fn capture_gap_requires_explicit_reconciliation() {
    let state = vec![("a".into(), r#"{"kind":"agents","id":"a"}"#.into())];
    assert!(
        changes(
            state.clone(),
            state.clone(),
            &std::collections::BTreeSet::new(),
            false
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        changes(
            state.clone(),
            vec![],
            &std::collections::BTreeSet::new(),
            false
        )
        .is_err()
    );
    assert_eq!(
        changes(state, vec![], &std::collections::BTreeSet::new(), true).unwrap()[0].1,
        super::tombstone("agents", "a")
    );
    assert!(defaults(vec![("agent_tools:codex".into(), Value::Null)], None).is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change of a browser's preferences and a start write them differently.
    #[test]
    fn the_order_of_fields_is_no_change() {
        let owned = |raw: &str| vec![("a".to_owned(), raw.to_owned())];
        let written =
            owned(r#"{"kind":"notifications","id":"n","version":1,"fields":{"failed":true}}"#);
        let compared = |raw| {
            changes(
                written.clone(),
                owned(raw),
                &std::collections::BTreeSet::new(),
                false,
            )
        };
        let same = r#"{"version":1,"kind":"notifications","id":"n","fields":{"failed":true}}"#;
        assert!(compared(same).unwrap().is_empty());
        let other = r#"{"version":1,"kind":"notifications","id":"n","fields":{"failed":false}}"#;
        assert!(compared(other).is_err());
    }

    use crate::store::{Store, policy_profiles::EffectivePolicy, reader_floor::AgentRevision};

    #[tokio::test]
    async fn policy_profiles_portolan_legacy_watermark_and_unbound_heads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("upgrade.sqlite").display()
        );
        let db = Store::connect(&url, dir.path().into()).await?;
        db.migrate().await?;
        db.execute_for_test("INSERT INTO users(id,username,password_algo,password_hash) VALUES ('root','policy-fixture','fixture','fixture')").await?;
        let d: AgentRevision = serde_json::from_value(serde_json::json!({
            "runtime":"codex","backend_id":"codex.openai","account_id":"a","model":null,"effort":null,
            "override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":["skill://review/SKILL.md"],"budgets":{},"concurrency":2,"roles":[],"unattended_eligible":false
        }))?;
        let id = db.create_agent("root", "Existing", &d, None).await?;
        let (free, _) = db
            .append_resource_revision(
                "root",
                &Resource::Profile(EffectivePolicy::default()),
                None,
                false,
            )
            .await?;
        let old = super::super::agent_index_projection(
            &id,
            "Existing",
            &[],
            &d.skills,
            &d.model,
            &d.effort,
        )?;
        db.execute_for_test("INSERT INTO portolan_watermark(singleton,accepted) VALUES(1,1)")
            .await?;
        db.execute_for_test(&format!("INSERT INTO portolan_audit(revision,owner_id,operation_id,digest,actor,privileged,accepted_ms,projection) VALUES(1,'root','old','digest','actor',FALSE,1,'{old}')")).await?;
        let capture = || db.start_capture(|_| Ok(()), |_, v| v, Some("root"), false);
        db.execute_for_test("UPDATE agents SET name='Unexpected'")
            .await?;
        assert!(capture().await.is_err());
        db.execute_for_test("UPDATE agents SET name='Existing'")
            .await?;
        capture().await?;
        let pending = db.portolan_pending().await?;
        let docs = pending
            .iter()
            .map(|row| serde_json::from_str::<Value>(&row.projection))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(docs.iter().any(|v| v["id"] == id
            && v["fields"]["concurrency"] == 2
            && v["fields"]["bindings"].is_array()));
        assert!(
            docs.iter()
                .any(|v| v["kind"] == "resources" && v["id"] == free)
        );
        let restarted = Store::connect(&url, dir.path().into()).await?;
        restarted.migrate().await?;
        restarted
            .start_capture(|_| Ok(()), |_, v| v, Some("root"), false)
            .await?;
        let count = restarted.portolan_history().await?.len();
        assert!(count > pending.len() + 1);
        let restarted = Store::connect(&url, dir.path().into()).await?;
        restarted.migrate().await?;
        restarted
            .start_capture(|_| Ok(()), |_, v| v, Some("root"), false)
            .await?;
        assert_eq!(count, restarted.portolan_history().await?.len());
        Ok(())
    }
}
