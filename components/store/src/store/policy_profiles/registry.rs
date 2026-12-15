//! Append-only owner registries. Only closed enum variants select SQL identifiers.
use super::{EffectivePolicy, snapshot::canonical};
use crate::store::{
    PostgresStorage, SqliteStorage, StorageBackend, Store, mcp_servers::Server,
    observed_sql as sql, reader_floor::AgentRevision, skills::Skill,
};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Resource {
    Profile(EffectivePolicy),
    Defaults {
        revisions: [i64; 3],
        content: String,
        policy: EffectivePolicy,
    },
    Skill(Skill),
    Mcp(Server),
    Explicit {
        epoch: String,
        binding: crate::mcp_binding::Binding,
    },
    // An unresolved legacy reference carries no executable authority.
    CatalogRef(String),
    McpRef(String),
}
impl Resource {
    pub(in crate::store) fn table(&self) -> (&'static str, &'static str) {
        match self {
            Self::Profile(_) | Self::Defaults { .. } => ("policy_profiles", "pol"),
            Self::Skill(_) | Self::CatalogRef(_) => ("skills", "skl"),
            Self::Explicit { .. } | Self::Mcp(_) | Self::McpRef(_) => ("mcp_servers", "mcp"),
        }
    }
    pub(in crate::store) fn payload(&self) -> Result<(String, String)> {
        let payload = canonical(&(1, self))?;
        Ok((crate::digest::hex_sha256(payload.as_bytes()), payload))
    }
}
pub(in crate::store) fn projection(d: &AgentRevision) -> Vec<Resource> {
    let mut result = vec![Resource::Profile(EffectivePolicy {
        tools: d.tool_ceiling(),
        concurrency: Some(d.concurrency),
        ..Default::default()
    })];
    result.extend(
        d.skills
            .iter()
            .map(|name| super::catalog::skill(name, &d.runtime)),
    );
    result.extend(d.mcp_bindings.iter().cloned().map(Resource::McpRef));
    result
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Card {
    pub id: String,
    pub revision: i64,
    pub resource: Resource,
    pub affected_agents: Vec<String>,
    pub shared: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub id: String,
    pub revision: i64,
    pub constraints: Option<EffectivePolicy>,
}
fn matches_projection(
    wanted: &Resource,
    stored: Resource,
    limits: Option<&EffectivePolicy>,
) -> bool {
    let bounded = limits.is_none_or(|p| {
        *p == EffectivePolicy {
            tools: p.tools.clone(),
            sources: p.sources.clone(),
            ..Default::default()
        }
    });
    match (wanted, stored) {
        (Resource::Skill(wanted), Resource::Skill(skill)) => {
            limits.is_none() && wanted.catalog_id == skill.catalog_id
        }
        (Resource::McpRef(name), Resource::Mcp(server)) => {
            bounded && server.supported() && *name == server.name
        }
        (Resource::McpRef(name), Resource::Explicit { binding, epoch }) => {
            bounded
                && *name == binding.name
                && binding.validate().is_ok()
                && crate::mcp_binding::valid_epoch(&epoch)
        }
        (wanted, stored) => limits.is_none() && *wanted == stored,
    }
}
macro_rules! registry {
 ($storage:ty,$backend:ty)=>{
        impl $storage {
            pub(super) async fn append_resource(
                &self,
                tx: &mut sqlx::Transaction<'_, $backend>,
                owner: &str,
                resource: &Resource,
                head: Option<(&str, i64)>,
                archive: bool,
            ) -> Result<(String, i64)> {
                let (table, prefix) = resource.table();
                let (id, expected) = head.map_or_else(
                    || (crate::model::short_id::mint_m(prefix), 0),
                    |(id, n)| (id.to_owned(), n),
                );
                let revision = expected.checked_add(1).context("revision exhausted")?;
                let (digest, payload) = resource.payload()?;
                let changed=sql::query(&format!("INSERT INTO {table}(owner_user_id,id,revision,schema_version,payload,digest,archived)
         SELECT $1,$2,$3,1,$4,$5,$6 WHERE $7=COALESCE((SELECT MAX(revision) FROM {table} WHERE owner_user_id=$1 AND id=$2),0)
         AND NOT EXISTS(SELECT 1 FROM {table} WHERE owner_user_id=$1 AND id=$2 AND revision=$7 AND archived=TRUE)
         ON CONFLICT DO NOTHING")).bind(owner).bind(&id).bind(revision).bind(payload).bind(digest).bind(archive).bind(expected).execute(&mut **tx).await?;
                ensure!(changed.rows_affected() == 1, "resource_conflict");
                Ok((id, revision))
            }
            async fn adopt_set(
                &self,
                tx: &mut sqlx::Transaction<'_, $backend>,
                owner: &str,
                agent: &str,
                number: i64,
                d: &AgentRevision,
                set: &[Selection],
            ) -> Result<()> {
                let previous=self.bound_resources(tx,owner,agent,number-1).await?;
                let mut remaining = projection(d);
                let Resource::Profile(legacy)=remaining.remove(0) else {anyhow::bail!("missing_profile")};
                let mut combined=EffectivePolicy::default();
                let mut skills=Vec::new();
                for pin in set {
                    let table = match pin.id.split_once('-').map(|p| p.0) {
                        Some("pol") => "policy_profiles",
                        Some("skl") => "skills",
                        Some("mcp") => "mcp_servers",
                        _ => anyhow::bail!("invalid_resource"),
                    };
                    let (payload,digest):(String,String)=sql::query_as(&format!("SELECT payload,digest FROM {table} WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND schema_version=1 AND ($4 OR (archived=FALSE AND NOT EXISTS(SELECT 1 FROM {table} newer WHERE newer.owner_user_id=$1 AND newer.id=$2 AND newer.revision>$3)))")).bind(owner).bind(&pin.id).bind(pin.revision).bind(previous.iter().any(|b|b.selection==*pin)).fetch_optional(&mut **tx).await?.context("resource_conflict")?;
                    let (version, resource): (u8, Resource) = serde_json::from_str(&payload)?;
                    ensure!(
                        version == 1
                            && resource.table().0 == table
                            && resource.payload()? == (digest, payload),
                        "invalid_resource"
                    );
                    if let Resource::Profile(mut policy)=resource {
                        if let Some(limits)=&pin.constraints{policy.restrict(limits);}
                        combined.restrict(&policy);
                    }else{
                        if let Resource::Skill(skill)=&resource{
                            skills.push(skill.clone());
                        }
                        let old=previous.iter().find(|b|b.definition.identity()==resource.identity());
                        if !old.is_some_and(|b|b.allows(&resource,pin)){
                            let req=crate::store::portolan::authorization::request().context("step_up_required")?;
                            req.check(owner,true)?;
                            ensure!(matches!(req.purpose,crate::store::portolan::authorization::Purpose::AgentPatch{..}) && req.digest==adoption_digest(owner,agent,number-1,set),"step_up_required");
                        }
                        let index=remaining.iter().position(|wanted|matches_projection(wanted,resource.clone(),pin.constraints.as_ref())).context("rollback_mismatch")?;
                        remaining.swap_remove(index);
                    }
                    sql::query(&format!("INSERT INTO agent_{table}(owner_user_id,agent_id,agent_revision,resource_id,resource_revision,constraints) VALUES($1,$2,$3,$4,$5,$6)")).bind(owner).bind(agent).bind(number).bind(&pin.id).bind(pin.revision).bind(pin.constraints.as_ref().map(canonical).transpose()?).execute(&mut **tx).await?;
                }
                let mut admitted=combined.clone();
                admitted.restrict(&legacy);
                ensure!(skills.iter().all(|skill|skill.compatible(&d.runtime,agent,&admitted)),"incompatible_skill");
                ensure!(remaining.is_empty() && combined.rollback_parity(&legacy).is_ok(),"rollback_mismatch");
                Ok(())
            }
            pub(in crate::store) async fn index_resources(
                &self,
                tx: &mut sqlx::Transaction<'_, $backend>,
                owner: &str,
                agent: &str,
                number: i64,
                d: &AgentRevision,
                selections: Option<&[Selection]>,
            ) -> Result<Vec<String>> {
                Box::pin(async {
                let mut projections=Vec::new();
                if let Some(set) = selections {
                    self.adopt_set(tx, owner, agent, number, d, set).await?;
                    return Ok(projections);
                }
                let mut carry=std::collections::BTreeSet::new();
                let mut previous_pins=Vec::new();
                if number>1 && number<4_503_599_627_370_496{
                    let previous:Option<String>=sql::query_scalar("SELECT payload FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision=$3").bind(owner).bind(agent).bind(number-1).fetch_optional(&mut **tx).await?;
                    if let Some(payload)=previous{
                        let old:AgentRevision=serde_json::from_str(&payload)?;
                        previous_pins=self.bound_resources(tx,owner,agent,number-1).await?;
                        ensure!(previous_pins.iter().filter(|b|b.definition.identity().is_some()).count()==old.skills.len()+old.mcp_bindings.len(),"missing_resource");
                        let shared:bool=sql::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_policy_profiles b WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 AND (b.constraints IS NOT NULL OR EXISTS(SELECT 1 FROM agent_policy_profiles x WHERE x.owner_user_id=b.owner_user_id AND x.resource_id=b.resource_id AND x.agent_id<>b.agent_id) OR EXISTS(SELECT 1 FROM policy_profiles h WHERE h.owner_user_id=b.owner_user_id AND h.id=b.resource_id AND h.revision>b.resource_revision))) OR (SELECT COUNT(*) FROM agent_policy_profiles WHERE owner_user_id=$1 AND agent_id=$2 AND agent_revision=$3)>1").bind(owner).bind(agent).bind(number-1).fetch_one(&mut **tx).await?;
                        if shared{
                            ensure!(old.tool_ceiling()==d.tool_ceiling() && old.concurrency==d.concurrency && old.budgets==d.budgets,"explicit_profile_adoption_required");
                            sql::query("INSERT INTO agent_policy_profiles(owner_user_id,agent_id,agent_revision,resource_id,resource_revision,constraints) SELECT owner_user_id,agent_id,$4,resource_id,resource_revision,constraints FROM agent_policy_profiles WHERE owner_user_id=$1 AND agent_id=$2 AND agent_revision=$3").bind(owner).bind(agent).bind(number-1).bind(number).execute(&mut **tx).await?;
                            carry.insert("policy_profiles");
                        }
                    }
                }
                for resource in projection(d) {
                    if carry.contains(resource.table().0){continue;}
                    let (table, _) = resource.table();
                    if let Some(identity)=resource.identity()
                      && let Some(old)=previous_pins.iter().find(|b|b.definition.identity()==Some(identity)){
                        let pin=&old.selection;
                        if let Resource::Skill(skill)=&old.definition{
                            ensure!(skill.compatible(&d.runtime,agent,&EffectivePolicy{tools:d.tool_ceiling(),..Default::default()}),"incompatible_skill");
                        }
                        sql::query(&format!("INSERT INTO agent_{table}(owner_user_id,agent_id,agent_revision,resource_id,resource_revision,constraints) VALUES($1,$2,$3,$4,$5,$6)")).bind(owner).bind(agent).bind(number).bind(&pin.id).bind(pin.revision).bind(pin.constraints.as_ref().map(canonical).transpose()?).execute(&mut **tx).await?;
                        continue;
                    }
                    let prior: Option<(String, i64)> = if number > 1
                        && number < 4_503_599_627_370_496
                        && table == "policy_profiles"
                    {
                        sql::query_as("SELECT b.resource_id,b.resource_revision FROM agent_policy_profiles b WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 AND b.constraints IS NULL AND NOT EXISTS(SELECT 1 FROM agent_policy_profiles x WHERE x.owner_user_id=b.owner_user_id AND x.resource_id=b.resource_id AND x.agent_id<>b.agent_id)").bind(owner).bind(agent).bind(number-1).fetch_optional(&mut **tx).await?
                    } else {
                        None
                    };
                    let (id, revision) = self
                        .append_resource(
                            tx,
                            owner,
                            &resource,
                            prior.as_ref().map(|(id, n)| (id.as_str(), *n)),
                            false,
                        )
                        .await?;
                    if matches!(resource,Resource::Profile(_)|Resource::Skill(_)|Resource::Mcp(_)){
                        projections.push(resource_document(&id,revision,false,&resource)?);
                    }
                    sql::query(&format!("INSERT INTO agent_{table}(owner_user_id,agent_id,agent_revision,resource_id,resource_revision) VALUES($1,$2,$3,$4,$5)")).bind(owner).bind(agent).bind(number).bind(id).bind(revision).execute(&mut **tx).await?;
                }
                Ok(projections)
                }).await
            }
            async fn backfill_resources(&self) -> Result<()> {
                let rows:Vec<(String,String,i64,String)>=sql::query_as("SELECT owner_user_id,agent_id,revision,payload FROM agent_revisions r WHERE schema_version=1 AND NOT EXISTS(SELECT 1 FROM agent_policy_profiles b WHERE b.owner_user_id=r.owner_user_id AND b.agent_id=r.agent_id AND b.agent_revision=r.revision) ORDER BY owner_user_id,agent_id,revision").fetch_all(&self.pool).await?;
                for (owner, agent, revision, payload) in rows {
                    let Ok(d) = serde_json::from_str::<AgentRevision>(&payload) else {
                        continue;
                    };
                    if d.validate().is_err() {
                        continue;
                    }
                    let mut tx = self.policy_write_tx("policy_profiles::backfill_resources").await?;
                    let missing:bool=sql::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_revisions r WHERE owner_user_id=$1 AND agent_id=$2 AND revision=$3 AND payload=$4 AND NOT EXISTS(SELECT 1 FROM agent_policy_profiles WHERE owner_user_id=$1 AND agent_id=$2 AND agent_revision=$3))").bind(&owner).bind(&agent).bind(revision).bind(payload).fetch_one(&mut *tx).await?;
                    if missing {
                        self.index_resources(&mut tx, &owner, &agent, revision, &d, None)
                            .await?;
                    }
                    sql::commit(tx).await?;
                }
                Ok(())
            }
        }

 };
}
registry!(PostgresStorage, sqlx::Postgres);
registry!(SqliteStorage, sqlx::Sqlite);
impl Store {
    /// Resource changes never move a consumer. The adoption CAS validates the
    /// entire set and rollback projection again under the Agent write lock.
    pub async fn append_resource_revision(
        &self,
        owner: &str,
        resource: &Resource,
        expected: Option<(&str, i64)>,
        archive: bool,
    ) -> Result<(String, i64)> {
        ensure!(
            !owner.is_empty()
                && expected.is_none_or(
                    |(id, n)| n > 0 && id.starts_with(&format!("{}-", resource.table().1))
                )
                && (!archive || expected.is_some()),
            "invalid_resource"
        );
        match resource {
            Resource::Profile(p) => ensure!(
                p.sandboxes.as_ref().is_none_or(|s| !s.is_empty()),
                "invalid_profile"
            ),
            Resource::Skill(s) => ensure!(
                !s.runtimes.is_empty() && !s.catalog_id.is_empty(),
                "invalid_skill"
            ),
            Resource::Mcp(m) => ensure!(
                m.supported() && !m.tools.is_empty() && !m.name.is_empty(),
                "invalid_mcp"
            ),
            _ => anyhow::bail!("unresolved_resource"),
        }
        let barrier = self.portolan.admit().await?;
        macro_rules! append {
            ($db:expr) => {{
                let mut tx = $db
                    .policy_write_tx("policy_profiles::append_resource_revision")
                    .await?;
                let pin = $db
                    .append_resource(&mut tx, owner, resource, expected, archive)
                    .await?;
                if barrier.enabled {
                    let projection = resource_document(&pin.0, pin.1, archive, resource)?;
                    let digest = crate::digest::hex_sha256(projection.as_bytes());
                    $db.append_portolan(
                        &mut tx,
                        crate::store::portolan::Edit {
                            owner,
                            operation: &format!("resource-{}-{}", pin.0, pin.1),
                            digest: &digest,
                            agent_session: None,
                            base: None,
                            projection,
                            privileged: false,
                        },
                    )
                    .await?;
                }
                sql::commit(tx).await?;
                self.portolan.notify.notify_one();
                Ok(pin)
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => append!(db),
            StorageBackend::Sqlite(db) => append!(db),
        }
    }
    pub(in crate::store) async fn index_agent_resources(&self) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.backfill_resources().await,
            StorageBackend::Sqlite(db) => db.backfill_resources().await,
        }
    }
}

#[derive(sqlx::FromRow)]
struct ProfileRow {
    id: String,
    revision: i64,
    payload: String,
    digest: String,
    agent_id: String,
    shared: bool,
}
impl Store {
    /// One card per pinned revision. A newer head does not change a consumer's view.
    pub async fn profile_cards(&self, owner: &str) -> Result<Vec<Card>> {
        const QUERY: &str = "SELECT p.id,p.revision,p.payload,p.digest,b.agent_id,EXISTS(SELECT 1 FROM agent_policy_profiles x WHERE x.owner_user_id=b.owner_user_id AND x.resource_id=b.resource_id AND x.agent_id<>b.agent_id) AS shared FROM policy_profiles p JOIN agent_policy_profiles b ON b.owner_user_id=p.owner_user_id AND b.resource_id=p.id AND b.resource_revision=p.revision JOIN agents a ON a.owner_user_id=b.owner_user_id AND a.id=b.agent_id AND a.current_revision=b.agent_revision WHERE p.owner_user_id=$1 AND a.archived=FALSE ORDER BY p.id,p.revision,b.agent_id";
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as::<_, ProfileRow>(QUERY)
                    .bind(owner)
                    .fetch_all(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as::<_, ProfileRow>(QUERY)
                    .bind(owner)
                    .fetch_all(&db.pool)
                    .await?
            }
        };
        let mut cards = Vec::<Card>::new();
        for row in rows {
            if let Some(card) = cards
                .last_mut()
                .filter(|c| c.id == row.id && c.revision == row.revision)
            {
                card.affected_agents.push(row.agent_id);
                continue;
            }
            let (schema, resource): (u8, Resource) = serde_json::from_str(&row.payload)?;
            ensure!(
                schema == 1
                    && matches!(resource, Resource::Profile(_))
                    && resource.payload()? == (row.digest, row.payload),
                "invalid profile"
            );
            cards.push(Card {
                id: row.id,
                revision: row.revision,
                resource,
                affected_agents: vec![row.agent_id],
                shared: row.shared,
            });
        }
        Ok(cards)
    }
}

impl Store {
    pub async fn pinned_profiles(
        &self,
        owner: &str,
        agent: &str,
        revision: i64,
    ) -> Result<Vec<super::Floor>> {
        const QUERY: &str = "SELECT p.id,p.revision,p.payload,p.digest,b.constraints FROM policy_profiles p JOIN agent_policy_profiles b ON b.owner_user_id=p.owner_user_id AND b.resource_id=p.id AND b.resource_revision=p.revision WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3 ORDER BY p.id";
        type Row = (String, i64, String, String, Option<String>);
        let rows: Vec<Row> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(QUERY)
                    .bind(owner)
                    .bind(agent)
                    .bind(revision)
                    .fetch_all(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(QUERY)
                    .bind(owner)
                    .bind(agent)
                    .bind(revision)
                    .fetch_all(&db.pool)
                    .await?
            }
        };
        ensure!(!rows.is_empty(), "missing_policy_profile");
        rows.into_iter()
            .map(|(id, n, payload, digest, limits)| {
                let (schema, resource): (u8, Resource) = serde_json::from_str(&payload)?;
                ensure!(
                    schema == 1 && resource.payload()? == (digest, payload),
                    "invalid_profile"
                );
                let Resource::Profile(mut policy) = resource else {
                    anyhow::bail!("invalid_profile")
                };
                if let Some(limits) = limits {
                    policy.restrict(&serde_json::from_str(&limits)?);
                }
                Ok(super::Floor {
                    kind: super::Input::Profile,
                    id,
                    revision: u64::try_from(n)?,
                    policy,
                })
            })
            .collect()
    }
}

pub fn adoption_digest(owner: &str, agent: &str, expected: i64, set: &[Selection]) -> String {
    crate::managed_calls::canonical_digest(&serde_json::json!([
        "adopt-resources",
        owner,
        agent,
        expected,
        set
    ]))
}

pub(in crate::store) fn resource_document(
    id: &str,
    revision: i64,
    archived: bool,
    r: &Resource,
) -> Result<String> {
    ensure!(
        matches!(
            r,
            Resource::Profile(_) | Resource::Mcp(_) | Resource::Skill(_)
        ),
        "unsupported registry projection"
    );
    Ok(serde_json::json!({"version":1,"kind":"resources","id":id,"fields":{"revision":revision,"archived":archived,"definition":r}}).to_string())
}
