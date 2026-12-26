//! Seed metadata only. A copied selection is never a grant to launch, and the
//! live Skill configuration remains owned by the preferences writer.
use super::{registry::Resource, snapshot::canonical};
use crate::mcp_binding::{Binding, valid_epoch, validate_bindings};
use crate::store::{
    Store, agents::home::change::Change, observed_sql as sql, preferences::skills::catalog,
    skills::Skill,
};
use anyhow::{Result, ensure};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

pub(in crate::store) fn skill(name: &str, runtime: &str) -> Resource {
    let Some(def) = catalog::get(name) else {
        return Resource::CatalogRef(name.to_owned());
    };
    Resource::Skill(Skill {
        catalog_id: def.id.into(),
        summary: def.description.into(),
        triggers: [def.slash_command()].into(),
        runtimes: [runtime.to_owned()].into(),
        agents: None,
        requires: super::Names::new(),
    })
}

fn explicit(owner: &str, value: &Value) -> Option<Vec<Resource>> {
    let epoch = value["epoch"].as_str()?;
    if !valid_epoch(epoch)
        || value["placement"]["owner"].as_str() != Some(owner)
        || !matches!(value["schema"].as_u64(), Some(1 | 2))
    {
        return None;
    }
    let mut bindings: Vec<Binding> = serde_json::from_value(value["bindings"].clone()).ok()?;
    validate_bindings(&bindings).ok()?;
    for binding in &mut bindings {
        binding.sources.sort();
        binding.tools.sort();
    }
    Some(
        bindings
            .into_iter()
            .map(|binding| Resource::Explicit {
                epoch: epoch.to_owned(),
                binding,
            })
            .collect(),
    )
}

pub(in crate::store) fn seed_id(
    owner: &str,
    source: &str,
    digest: &str,
    prefix: &str,
) -> Result<String> {
    let key = Sha256::digest(canonical(&(owner, source, &digest))?.as_bytes());
    let id =
        crate::model::short_id::mint_deterministic(prefix, &key, crate::model::short_id::TIER_L);
    Ok(id)
}

pub(in crate::store) fn is_catalog_seed(owner: &str, id: &str, r: &Resource) -> Result<bool> {
    let Resource::Skill(s) = r else {
        return Ok(false);
    };
    let Some(def) = catalog::get(&s.catalog_id) else {
        return Ok(false);
    };
    let Some(runtime) = s.runtimes.first() else {
        return Ok(false);
    };
    Ok(&skill(def.id, runtime) == r
        && id == seed_id(owner, &def.digest(), &r.payload()?.0, r.table().1)?)
}

impl Store {
    /// Each owner's seeds in one commit.
    pub(in crate::store) async fn index_catalog(&self) -> Result<()> {
        let turn = self.change_catalog().await?;
        {
            // Discover owners only. Re-read the settings and marks under the
            // same writer that publishes this owner's index.
            const OWNERS: &str = concat!(
                "SELECT DISTINCT s.owner_user_id FROM sessions s JOIN settings t ON t.key=($1 || s.id) WHERE s.owner_user_id IS NOT NULL AND ",
                main_session_state!("s.id")
            );
            const INPUTS: &str = concat!(
                "SELECT t.key,t.revision,t.value FROM sessions s JOIN settings t ON t.key=($1 || s.id) WHERE s.owner_user_id=$2 AND ",
                main_session_state!("s.id")
            );
            let owners: Vec<(String, String)> = sql::query_as(
                "SELECT DISTINCT owner_user_id,payload FROM agent_revisions WHERE schema_version=1",
            )
            .fetch_all(&self.sqlite().pool)
            .await?;
            let mut runtimes = std::collections::BTreeSet::new();
            for (owner, data) in owners {
                if let Ok(d) =
                    serde_json::from_str::<crate::store::reader_floor::AgentRevision>(&data)
                    && d.validate().is_ok()
                {
                    runtimes.insert((owner, d.runtime));
                }
            }
            let mut seeds = std::collections::BTreeMap::<String, Vec<(Resource, String)>>::new();
            for (owner, runtime) in runtimes {
                let built_in = seeds.entry(owner).or_default();
                built_in.extend(
                    catalog::SKILLS
                        .iter()
                        .map(|def| (skill(def.id, &runtime), def.digest())),
                );
            }
            let prefix = crate::model::settings_keys::SESSION_MCP_BINDINGS_PREFIX;
            for owner in sql::query_scalar::<_, String>(OWNERS)
                .bind(prefix)
                .fetch_all(&self.sqlite().pool)
                .await?
            {
                seeds.entry(owner).or_default();
            }
            for (owner, built_in) in seeds {
                let mut explicit_rows = Vec::new();
                let mut tx = self
                    .sqlite()
                    .policy_write_tx("policy_profiles::index_catalog")
                    .await?;
                let rows: Vec<(String, i64, Value)> = sql::query_as(INPUTS)
                    .bind(prefix)
                    .bind(&owner)
                    .fetch_all(&mut *tx)
                    .await?;
                for (key, revision, raw) in rows {
                    if let Some(resources) = explicit(&owner, &raw) {
                        let source = canonical(&(key, revision))?;
                        explicit_rows.extend(
                            resources
                                .into_iter()
                                .map(|resource| (resource, source.clone())),
                        );
                    }
                }
                if built_in.is_empty() && explicit_rows.is_empty() {
                    sql::rollback(tx).await?;
                    continue;
                }
                for (resource, source) in built_in.iter().chain(&explicit_rows) {
                    let (digest, payload) = resource.payload()?;
                    let (table, prefix) = resource.table();
                    let id = seed_id(&owner, source, &digest, prefix)?;
                    let changed=sql::query(&format!("INSERT INTO {table}(owner_user_id,id,revision,schema_version,payload,digest,archived) VALUES($1,$2,1,1,$3,$4,FALSE) ON CONFLICT DO NOTHING")).bind(&owner).bind(&id).bind(&payload).bind(&digest).execute(&mut *tx).await?;
                    if changed.rows_affected() == 0 {
                        let existing:String=sql::query_scalar(&format!("SELECT digest FROM {table} WHERE owner_user_id=$1 AND id=$2 AND revision=1")).bind(&owner).bind(&id).fetch_one(&mut *tx).await?;
                        ensure!(existing == digest, "catalog identity conflict");
                    }
                }
                let change = Change::Seed {
                    resources: explicit_rows,
                };
                self.sqlite()
                    .commit_catalog(tx, &turn, &owner, change, &[])
                    .await?;
            }
        };
        Ok(())
    }
}
