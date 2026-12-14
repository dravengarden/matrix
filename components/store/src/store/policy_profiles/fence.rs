//! Recovery starts at the creation intent. Never infer legacy status from
//! absence of the projection which a predecessor would otherwise repair.
use super::{
    EffectivePolicy, Floor,
    snapshot::{Scope, Snapshot},
};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Context as _, Result, ensure};

#[derive(sqlx::FromRow)]
pub(in crate::store) struct Evidence {
    schema: i64,
    owner: Option<String>,
    session: String,
    placement: String,
    incarnation: i64,
    agent_no: Option<i32>,
    agent: Option<String>,
    revision: Option<i64>,
    policy_digest: Option<String>,
    policy_snapshot: Option<String>,
}
impl Evidence {
    pub(in crate::store) fn verify(self) -> Result<Snapshot> {
        ensure!(self.schema == 1, "unsupported policy schema");
        Snapshot::verify(
            &Scope {
                owner: self.owner.context("missing policy owner")?,
                session: self.session,
                placement: self.placement,
                incarnation: self.incarnation,
                agent_no: self.agent_no.context("missing policy binding")?,
                agent: self.agent.context("pending policy")?,
                revision: self.revision.context("pending policy")?,
            },
            self.policy_digest.as_deref().context("pending policy")?,
            self.policy_snapshot.as_deref().context("pending policy")?,
        )
    }
}
macro_rules! evidence {
 ($stamp:literal)=>{concat!("SELECT s.required_policy_schema AS schema,s.owner_user_id AS owner,s.id AS session,s.machine_id AS placement,", $stamp," AS incarnation,a.agent_no,a.agent_id AS agent,a.agent_revision AS revision,a.policy_digest,a.policy_snapshot FROM sessions s LEFT JOIN session_agents a ON a.session_id=s.id AND a.state='active' WHERE s.required_policy_schema IS NOT NULL AND (CAST($1 AS TEXT) IS NULL OR s.id=$1)")};
}
pub(in crate::store) use evidence;
impl Store {
    async fn pending_intent(&self, id: Option<&str>) -> Result<bool> {
        const SQL: &str = "SELECT EXISTS(SELECT 1 FROM session_policy_intents WHERE CAST($1 AS TEXT) IS NULL OR session_id=$1)";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(SQL).bind(id).fetch_one(&db.pool).await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(SQL).bind(id).fetch_one(&db.pool).await?
            }
        })
    }
    pub(in crate::store) async fn verify_policy_index(&self) -> Result<()> {
        ensure!(!self.pending_intent(None).await?, "pending_policy_intent");
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as::<_, Evidence>(evidence!(
                    "round(extract(epoch FROM s.created_at) * 1000)::bigint"
                ))
                .bind(None::<&str>)
                .fetch_all(&db.pool)
                .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as::<_, Evidence>(evidence!("s.created_at_ms"))
                    .bind(None::<&str>)
                    .fetch_all(&db.pool)
                    .await?
            }
        };
        for row in rows {
            row.verify()?;
        }
        Ok(())
    }
    pub async fn frozen_policy(&self, session: &str) -> Result<Option<Snapshot>> {
        ensure!(
            !self.pending_intent(Some(session)).await?,
            "pending_policy_intent"
        );
        let row = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as::<_, Evidence>(evidence!(
                    "round(extract(epoch FROM s.created_at) * 1000)::bigint"
                ))
                .bind(session)
                .fetch_optional(&db.pool)
                .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as::<_, Evidence>(evidence!("s.created_at_ms"))
                    .bind(session)
                    .fetch_optional(&db.pool)
                    .await?
            }
        };
        row.map(Evidence::verify).transpose()
    }
    pub async fn enforce_policy(
        &self,
        session: &str,
        current: Vec<Floor>,
    ) -> Result<Option<EffectivePolicy>> {
        self.frozen_policy(session)
            .await?
            .map(|p| {
                p.enforce(current)
                    .map_err(|reason| anyhow::anyhow!("policy denied {reason:?}"))
            })
            .transpose()
    }
}

#[derive(sqlx::FromRow)]
pub(in crate::store) struct Intent {
    owner: String,
    agent: String,
    revision: i64,
    placement: String,
    incarnation: i64,
    inputs: String,
    payload: String,
    account: String,
    provider: String,
}
impl Intent {
    pub(in crate::store) fn binding(
        &self,
        session: &str,
    ) -> Result<(String, i64, String, String, String)> {
        let d: crate::store::reader_floor::AgentRevision = serde_json::from_str(&self.payload)?;
        ensure!(
            d.account_id == self.account
                && cowboy_provider_sdk::backend::legacy_backend(&self.provider)
                    == Some(&d.backend_id),
            "policy account mismatch"
        );
        let (pins, inputs) = serde_json::from_str(&self.inputs)?;
        let scope = Scope {
            owner: self.owner.clone(),
            session: session.into(),
            placement: self.placement.clone(),
            incarnation: self.incarnation,
            agent_no: 1,
            agent: self.agent.clone(),
            revision: self.revision,
        };
        let (digest, json) = Snapshot::admit(scope, pins, inputs)?.encode()?;
        Ok((
            self.agent.clone(),
            self.revision,
            d.backend_id,
            digest,
            json,
        ))
    }
}
impl Store {
    /// Called only after owner-scoped admission, before publishing a registration.
    pub async fn reserve_session_policy(
        &self,
        session: &str,
        owner: &str,
        agent: &str,
        revision: i64,
        inputs: &[Floor],
    ) -> Result<()> {
        self.policy_bundle(Some(session), owner, agent, revision, inputs)
            .await
            .map(drop)
    }
    pub async fn destination_policy(&self, scope: Scope, inputs: &[Floor]) -> Result<Snapshot> {
        let (pins, rows) = self
            .policy_bundle(None, &scope.owner, &scope.agent, scope.revision, inputs)
            .await?;
        Snapshot::admit(scope, pins, rows)
    }
    async fn policy_bundle(
        &self,
        session: Option<&str>,
        owner: &str,
        agent: &str,
        revision: i64,
        inputs: &[Floor],
    ) -> Result<(std::collections::BTreeSet<super::snapshot::Pin>, Vec<Floor>)> {
        use super::snapshot::{Pin, canonical};
        let definition = self
            .agent_revision(owner, agent, revision)
            .await?
            .context("agent_not_found")?;
        let maximum = EffectivePolicy::resolve(inputs)
            .map_err(|reason| anyhow::anyhow!("policy denied {reason:?}"))?;
        let capabilities = maximum.tools.clone().unwrap_or_default();
        let colocated = inputs
            .iter()
            .find(|f| f.kind == super::Input::RuntimeMachine)
            .zip(
                inputs
                    .iter()
                    .find(|f| f.kind == super::Input::WorkspaceMachine),
            )
            .is_some_and(|(a, b)| a.id == b.id);
        let mut inputs = inputs.to_vec();
        macro_rules! reserve {($db:expr)=>{{
                let mut tx = sql::begin(&$db.pool).await?;
                let mut pins = std::collections::BTreeSet::new();
                for table in ["policy_profiles", "skills", "mcp_servers"] {
                    let rows:Vec<(String,i64,String,String,Option<String>,bool)>=sql::query_as(&format!("SELECT b.resource_id,b.resource_revision,r.payload,r.digest,b.constraints,h.archived FROM agent_{table} b JOIN {table} r ON r.owner_user_id=b.owner_user_id AND r.id=b.resource_id AND r.revision=b.resource_revision JOIN {table} h ON h.owner_user_id=r.owner_user_id AND h.id=r.id AND h.revision=(SELECT MAX(revision) FROM {table} WHERE owner_user_id=r.owner_user_id AND id=r.id) WHERE b.owner_user_id=$1 AND b.agent_id=$2 AND b.agent_revision=$3")).bind(owner).bind(agent).bind(revision).fetch_all(&mut *tx).await?;
                    for (id, n, payload, digest, constraints, archived) in rows {
                        ensure!(
                            !archived
                                && crate::digest::hex_sha256(payload.as_bytes()) == digest,
                            "unavailable policy resource"
                        );
                        let (schema, resource): (u8, super::registry::Resource) =
                            serde_json::from_str(&payload)?;
                        ensure!(schema == 1, "unsupported policy resource");
                        let mut epoch=None;
                        match resource {
                            super::registry::Resource::Profile(mut policy) => {
                                if let Some(limits)=constraints {policy.restrict(&serde_json::from_str(&limits)?);}
                                ensure!(inputs.iter().any(|f|f.kind==super::Input::Profile && f.id==id && f.revision==n.cast_unsigned() && f.policy==policy),"missing policy input");
                            }
                            super::registry::Resource::Skill(skill) => {
                                ensure!(constraints.is_none() && skill.compatible(&definition.runtime,agent,&capabilities)
                                    && definition.skills.iter().any(|name|crate::store::preferences::skills::catalog::get(name).is_some_and(|entry|entry.id==skill.catalog_id)),
                                    "incompatible skill");
                            }
                            super::registry::Resource::CatalogRef(_)=>anyhow::bail!("unresolved skill"),
                            resource => {
                                let signed=inputs.iter_mut().find(|f|f.kind==super::Input::Signed).context("missing MCP grant")?;
                                let limits=constraints.as_deref().map(serde_json::from_str).transpose()?;
                                epoch=Some(authorize_server(&resource,&definition,signed,colocated,limits)?);
                            }
                        }
                        pins.insert(Pin {
                            id,
                            revision: n,
                            epoch,
                        });
                    }
                }
                ensure!(pins.len()==definition.skills.len()+definition.mcp_bindings.len()+inputs.iter().filter(|f| f.kind==super::Input::Profile).count(), "missing resource set");
                let admitted=EffectivePolicy::resolve(&inputs).map_err(|reason|anyhow::anyhow!("policy denied {reason:?}"))?;
                if let Some(signed)=inputs.iter().find(|f|f.kind==super::Input::Signed){
                    ensure!(signed.policy.mcp.iter().flatten().all(|b|admitted.admits_binding(b,None)),"signed selection exceeds policy");
                }
                if let Some(session)=session {
                let data = canonical(&(&pins, &inputs))?;
                let result=sql::query("INSERT INTO session_policy_intents(session_id,owner_user_id,agent_id,agent_revision,required_policy_schema,inputs) SELECT $1,$2,$3,$4,1,$5 WHERE NOT EXISTS(SELECT 1 FROM sessions WHERE id=$1) ON CONFLICT(session_id) DO NOTHING").bind(session).bind(owner).bind(agent).bind(revision).bind(&data).execute(&mut *tx).await?;
                if result.rows_affected()!=1{
                    let previous:Option<String>=sql::query_scalar("SELECT inputs FROM session_policy_intents WHERE session_id=$1 AND owner_user_id=$2 AND agent_id=$3 AND agent_revision=$4 AND required_policy_schema=1 AND NOT EXISTS(SELECT 1 FROM sessions WHERE id=$1)").bind(session).bind(owner).bind(agent).bind(revision).fetch_optional(&mut *tx).await?;
                    ensure!(same_reservation(previous.as_deref(),&data)?,"policy intent conflict");
                }
                }
                sql::commit(tx).await?;
                Ok((pins,inputs))
 }}}
        match &self.backend {
            StorageBackend::Postgres(db) => reserve!(db),
            StorageBackend::Sqlite(db) => reserve!(db),
        }
    }
}

fn authorize_server(
    resource: &super::registry::Resource,
    definition: &crate::store::reader_floor::AgentRevision,
    grant: &mut Floor,
    colocated: bool,
    limits: Option<EffectivePolicy>,
) -> Result<String> {
    use super::registry::Resource;
    use crate::store::mcp_servers::{Placement, Transport};
    let name = match resource {
        Resource::McpRef(name) => name,
        Resource::Mcp(server) => &server.name,
        Resource::Explicit { binding, .. } => &binding.name,
        _ => anyhow::bail!("unresolved MCP definition"),
    };
    ensure!(
        definition.mcp_bindings.contains(name),
        "unexpected MCP reference"
    );
    let active = grant
        .policy
        .mcp
        .iter_mut()
        .flatten()
        .find(|b| b.name == *name)
        .context("missing signed selection")?;
    match resource {
        Resource::Mcp(server) => {
            // Native transport runs on the execution Machine. A runtime
            // selection is reachable there only on a colocated placement.
            ensure!(
                server.transport == Transport::Stdio
                    && (server.placement == Placement::Workspace
                        || (server.placement == Placement::Runtime && colocated)),
                "unsupported MCP placement"
            );
            active.tools.retain(|t| server.tools.contains(t));
            active.sources.retain(|s| server.sources.contains(s));
        }
        Resource::Explicit { binding, .. } => {
            ensure!(binding.server == active.server, "MCP generation changed");
            active.tools.retain(|t| binding.tools.contains(t));
            active.sources.retain(|s| binding.sources.contains(s));
        }
        Resource::McpRef(_) => {}
        _ => anyhow::bail!("unsupported MCP resource"),
    }
    if let Some(limits) = limits {
        let EffectivePolicy { tools, sources, .. } = limits.clone();
        ensure!(
            limits
                == EffectivePolicy {
                    tools: tools.clone(),
                    sources: sources.clone(),
                    ..Default::default()
                },
            "unsupported MCP restriction"
        );
        if let Some(tools) = tools {
            active.tools.retain(|t| tools.contains(t));
        }
        if let Some(sources) = sources {
            active.sources.retain(|s| sources.contains(s));
        }
    }
    active.validate()?;
    Ok(grant.id.clone())
}

// Retry keeps the first randomly generated epoch. Every authority, revision,
// constraint and signed selection must otherwise be identical.
fn same_reservation(previous: Option<&str>, candidate: &str) -> Result<bool> {
    use super::snapshot::Pin;
    type Data = (std::collections::BTreeSet<Pin>, Vec<Floor>);
    let Some(raw) = previous else {
        return Ok(false);
    };
    let previous: Data = serde_json::from_str(raw)?;
    let (pins, mut rows): Data = serde_json::from_str(candidate)?;
    let old = previous.1.iter().find(|f| f.kind == super::Input::Signed);
    if let Some(old) = old
        && let Some(new) = rows.iter_mut().find(|f| f.kind == super::Input::Signed)
    {
        let epoch = std::mem::replace(&mut new.id, old.id.clone());
        let pins = pins
            .into_iter()
            .map(|mut pin| {
                if pin.epoch.as_deref() == Some(&epoch) {
                    pin.epoch = Some(old.id.clone());
                }
                pin
            })
            .collect();
        return Ok(previous == (pins, rows));
    }
    Ok(previous == (pins, rows))
}
