//! Read exact immutable pins, including those whose registry heads have moved.
use super::{
    registry::{Resource, Selection},
    rules,
};
use crate::store::{SqliteStorage, Store, observed_sql as sql};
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
pub(in crate::store) type Row = (String, i64, Option<String>, String, String);
pub(in crate::store) fn decode((id, revision, limits, payload, digest): Row) -> Result<Bound> {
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
/// The journal's text of an agent, with the pins of its head.
pub(in crate::store) fn bound_document(agent: &str, pins: &[Bound]) -> Result<String> {
    ensure!(!pins.is_empty(), "missing policy projection");
    let mut doc: Value = serde_json::from_str(agent)?;
    doc["fields"]["bindings"] = json!(pins);
    Ok(doc.to_string())
}
impl SqliteStorage {
    pub(in crate::store) async fn bound_resources(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        owner: &str,
        id: &str,
        n: i64,
    ) -> Result<Vec<Bound>> {
        let mut pins = Vec::new();
        for table in ["policy_profiles", "skills", "mcp_servers"] {
            let query = format!(
                "SELECT b.resource_id,b.resource_revision,b.constraints,r.payload,r.digest FROM agent_{table} b JOIN {table} r ON r.owner_user_id=b.owner_user_id AND r.id=b.resource_id AND r.revision=b.resource_revision WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 AND r.schema_version=1 ORDER BY b.resource_id"
            );
            for row in sql::query_as::<_, Row>(&query)
                .bind(owner)
                .bind(id)
                .bind(n)
                .fetch_all(&mut **tx)
                .await?
            {
                pins.push(decode(row)?);
            }
        }
        Ok(pins)
    }
    pub(in crate::store) async fn policy_projection(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        owner: &str,
        id: &str,
        name: &str,
        d: &crate::store::reader_floor::AgentRevision,
    ) -> Result<String> {
        let revision: i64 = sql::query_scalar(
            "SELECT current_revision FROM agents WHERE owner_user_id=$1 AND id=$2",
        )
        .bind(owner)
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        let pins = self.bound_resources(tx, owner, id, revision).await?;
        bound_document(
            &crate::store::portolan::agent_projection(id, name, d)?,
            &pins,
        )
    }
}

impl Store {
    pub async fn agent_resources(&self, owner: &str, agent: &str, n: i64) -> Result<Vec<Bound>> {
        let rows = self.catalog().await?.bound(owner, agent, n).await?;
        rows.into_iter().map(decode).collect()
    }
    pub async fn card_resource(
        &self,
        owner: &str,
        kind: &str,
        id: &str,
        revision: i64,
    ) -> Result<Bound> {
        let table = crate::store::card_reads::resource_table(kind)?;
        decode(
            self.catalog()
                .await?
                .resource(table, owner, id, revision)
                .await?,
        )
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
            let rows = self
                .catalog()
                .await?
                .heads(table, owner, kind.is_some())
                .await?;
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
    /// before the CAS can commit.
    pub(in crate::store) async fn project_additions(
        &self,
        owner: &str,
        d: &mut crate::store::reader_floor::AgentRevision,
        previous: &[Bound],
        set: &[Selection],
    ) -> Result<()> {
        let added = rules::added(previous, set);
        if added.is_empty() {
            return Ok(());
        }
        rules::name_added(d, &added, &self.resource_heads(owner).await?)
    }
}
