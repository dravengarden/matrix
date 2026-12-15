//! Read exact immutable pins, including those whose registry heads have moved.
use super::registry::{Resource, Selection};
use crate::store::{PostgresStorage, SqliteStorage, StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    pub selection: Selection,
    pub definition: Resource,
}

impl Resource {
    pub(super) fn identity(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Skill(s) => Some(("skills", &s.catalog_id)),
            Self::CatalogRef(id) => Some(("skills", id)),
            Self::Mcp(s) => Some(("mcp_servers", &s.name)),
            Self::McpRef(id) => Some(("mcp_servers", id)),
            Self::Explicit { binding, .. } => Some(("mcp_servers", &binding.name)),
            _ => None,
        }
    }
}

fn restricted(
    server: &crate::store::mcp_servers::Server,
    pin: &Selection,
) -> crate::store::mcp_servers::Server {
    let mut value = server.clone();
    if let Some(p) = &pin.constraints {
        if let Some(t) = &p.tools {
            value.tools.retain(|k| t.contains(k));
        }
        if let Some(s) = &p.sources {
            value.sources.retain(|k| s.contains(k));
        }
    }
    value
}
impl Bound {
    pub(super) fn allows(&self, new: &Resource, pin: &Selection) -> bool {
        if self.selection == *pin {
            return true;
        }
        match (&self.definition, new) {
            (Resource::McpRef(_), Resource::Mcp(_)) if self.selection.constraints.is_none() => true,
            (Resource::Mcp(old), Resource::Mcp(next)) => {
                let old = restricted(old, &self.selection);
                let next = restricted(next, pin);
                next.admission(&old, true, true).is_some()
            }
            (Resource::Skill(old), Resource::Skill(next)) => {
                next.runtimes.is_subset(&old.runtimes)
                    && old.requires.is_subset(&next.requires)
                    && old.agents.as_ref().is_none_or(|allowed| {
                        next.agents
                            .as_ref()
                            .is_some_and(|ids| ids.is_subset(allowed))
                    })
            }
            _ => false,
        }
    }
}
type Row = (String, i64, Option<String>, String, String);
fn decode((id, revision, limits, payload, digest): Row) -> Result<Bound> {
    let (version, definition): (u8, Resource) = serde_json::from_str(&payload)?;
    ensure!(
        version == 1 && definition.payload()? == (digest, payload),
        "invalid_resource"
    );
    Ok(Bound {
        selection: Selection {
            id,
            revision,
            constraints: limits.as_deref().map(serde_json::from_str).transpose()?,
        },
        definition,
    })
}
macro_rules! backend {
($storage:ty,$db:ty)=>{
impl $storage {
 pub(in crate::store) async fn bound_resources(&self,tx:&mut sqlx::Transaction<'_,$db>,owner:&str,id:&str,n:i64)->Result<Vec<Bound>>{
    let mut pins=Vec::new();
    for table in ["policy_profiles","skills","mcp_servers"]{
        let query=format!("SELECT b.resource_id,b.resource_revision,b.constraints,r.payload,r.digest FROM agent_{table} b JOIN {table} r ON r.owner_user_id=b.owner_user_id AND r.id=b.resource_id AND r.revision=b.resource_revision WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 AND r.schema_version=1 ORDER BY b.resource_id");
        for row in sql::query_as::<_,Row>(&query).bind(owner).bind(id).bind(n).fetch_all(&mut **tx).await?{
            pins.push(decode(row)?);
        }
    }
    Ok(pins)
 }
 pub(in crate::store) async fn policy_projection(&self,tx:&mut sqlx::Transaction<'_,$db>,owner:&str,id:&str,name:&str,d:&crate::store::reader_floor::AgentRevision)->Result<String>{
    let revision:i64=sql::query_scalar("SELECT current_revision FROM agents WHERE owner_user_id=$1 AND id=$2").bind(owner).bind(id).fetch_one(&mut **tx).await?;
    let pins=self.bound_resources(tx,owner,id,revision).await?;
    ensure!(!pins.is_empty(),"missing policy projection");
    let mut doc:Value=serde_json::from_str(&crate::store::portolan::agent_projection(id,name,d)?)?;
    doc["fields"]["bindings"]=json!(pins);
    Ok(doc.to_string())
 }
}
}}
backend!(PostgresStorage, sqlx::Postgres);
backend!(SqliteStorage, sqlx::Sqlite);

impl Store {
    pub async fn agent_resources(&self, owner: &str, agent: &str, n: i64) -> Result<Vec<Bound>> {
        macro_rules! read {
            ($db:expr) => {{
                let mut tx = sql::begin(&$db.pool).await?;
                let pins = $db.bound_resources(&mut tx, owner, agent, n).await?;
                sql::commit(tx).await?;
                Ok(pins)
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        }
    }
    pub async fn card_resource(
        &self,
        owner: &str,
        kind: &str,
        id: &str,
        revision: i64,
    ) -> Result<Bound> {
        let table = crate::store::card_reads::resource_table(kind)?;
        let query = format!(
            "SELECT id,revision,CAST(NULL AS TEXT),payload,digest FROM {table} r WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND NOT archived AND schema_version=1 AND NOT EXISTS(SELECT 1 FROM {table} h WHERE h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision>r.revision)"
        );
        macro_rules! read {
            ($db:expr) => {
                sql::query_as::<_, Row>(&query)
                    .bind(owner)
                    .bind(id)
                    .bind(revision)
                    .fetch_one(&$db.pool)
                    .await?
            };
        }
        decode(match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        })
    }
    pub async fn resource_heads(&self, owner: &str) -> Result<Vec<Bound>> {
        self.resource_index(owner, None).await
    }
    pub async fn resource_index(&self, owner: &str, kind: Option<&str>) -> Result<Vec<Bound>> {
        let mut list = Vec::new();
        for (k, table) in [
            ("skill", "skills"),
            ("mcp_server", "mcp_servers"),
            ("policy_profile", "policy_profiles"),
        ] {
            if kind.is_some_and(|name| name != k) {
                continue;
            }
            let limit = if kind.is_some() { "LIMIT 301" } else { "" };
            let query = format!(
                "SELECT id,revision,CAST(NULL AS TEXT),payload,digest FROM {table} r WHERE owner_user_id=$1 AND NOT archived AND schema_version=1 AND NOT EXISTS(SELECT 1 FROM {table} h WHERE h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision>r.revision) ORDER BY id {limit}"
            );
            macro_rules! read {
                ($db:expr) => {
                    sql::query_as::<_, Row>(&query)
                        .bind(owner)
                        .fetch_all(&$db.pool)
                        .await?
                };
            }
            let rows = match &self.backend {
                StorageBackend::Postgres(db) => read!(db),
                StorageBackend::Sqlite(db) => read!(db),
            };
            ensure!(kind.is_none() || rows.len() <= 300, "catalog too large");
            for row in rows {
                let b = decode(row)?;
                if matches!(
                    b.definition,
                    Resource::Skill(_) | Resource::Mcp(_) | Resource::Profile(_)
                ) {
                    list.push(b);
                }
            }
        }
        Ok(list)
    }
}

impl Store {
    /// Build the compatible inline projection. The transaction re-reads each
    /// immutable head and checks the exact selection digest and Cardea receipt
    /// before the CAS can commit. An omitted existing pin still fails parity.
    pub(in crate::store) async fn project_additions(
        &self,
        owner: &str,
        d: &mut crate::store::reader_floor::AgentRevision,
        previous: &[Bound],
        set: &[Selection],
    ) -> Result<()> {
        let changed = set
            .iter()
            .filter(|p| !p.id.starts_with("pol-") && !previous.iter().any(|b| b.selection == **p))
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return Ok(());
        }
        let heads = self.resource_heads(owner).await?;
        for pin in changed {
            let head = heads
                .iter()
                .find(|b| b.selection.id == pin.id && b.selection.revision == pin.revision)
                .ok_or_else(|| anyhow::anyhow!("resource_conflict"))?;
            match &head.definition {
                Resource::Skill(skill) => {
                    ensure!(
                        crate::store::preferences::skills::catalog::by_id(&skill.catalog_id)
                            .is_some(),
                        "unknown_skill"
                    );
                    if !d.skills.iter().any(|id| {
                        crate::store::preferences::skills::catalog::get(id)
                            .is_some_and(|entry| entry.id == skill.catalog_id)
                    }) {
                        d.skills.push(skill.catalog_id.clone());
                    }
                }
                Resource::Mcp(server) => {
                    if !d.mcp_bindings.contains(&server.name) {
                        d.mcp_bindings.push(server.name.clone());
                    }
                }
                _ => anyhow::bail!("invalid_resource"),
            }
        }
        Ok(())
    }
}
