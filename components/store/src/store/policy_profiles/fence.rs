//! Recovery starts at the creation intent. Never infer legacy status from
//! absence of the projection which a predecessor would otherwise repair.
use super::{
    EffectivePolicy, Floor,
    snapshot::{Scope, Snapshot},
};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Context as _, Result, ensure};

// Acquire the SQLite writer before reading pins or approval state. A deferred
// transaction cannot upgrade a stale WAL snapshot after a concurrent commit.
impl crate::store::SqliteStorage {
    pub(in crate::store) async fn policy_write_tx(
        &self,
        label: &'static str,
    ) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
        Ok(sql::immediate(&self.pool, label).await?)
    }
}

impl crate::store::PostgresStorage {
    pub(in crate::store) async fn policy_write_tx(
        &self,
        _label: &'static str,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>> {
        Ok(sql::begin(&self.pool).await?)
    }
}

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
                // Only a snapshot signed for the synthetic local owner can
                // validate a NULL users FK. Deleted users fail scope verification.
                owner: self.owner.unwrap_or_else(|| "local".to_owned()),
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
    ($stamp:literal, one) => { evidence!($stamp, " AND s.id = $1") };
    ($stamp:literal, all) => { evidence!($stamp, "") };
    ($stamp:literal, $filter:literal) => { concat!("SELECT s.required_policy_schema AS schema,s.owner_user_id AS owner,s.id AS session,s.machine_id AS placement,", $stamp," AS incarnation,a.agent_no,a.agent_id AS agent,a.agent_revision AS revision,a.policy_digest,a.policy_snapshot FROM sessions s LEFT JOIN session_agents a ON a.session_id=s.id AND a.state='active' WHERE s.required_policy_schema IS NOT NULL", $filter) };
}
pub(in crate::store) use evidence;

pub(in crate::store) const PENDING_SESSION: &str =
    "SELECT EXISTS(SELECT 1 FROM session_policy_intents i WHERE i.session_id = $1)";
/// An exact match is required for cleanup. A stale failure cannot cancel a
/// replacement or touch an already committed session.
#[derive(Clone, sqlx::FromRow)]
pub struct Reservation {
    session_id: String,
    owner_user_id: String,
    agent_id: String,
    agent_revision: i64,
    inputs: String,
}
tokio::task_local! {static REGISTERING:Reservation;}
impl Reservation {
    /// The session insert and projection must see the same reservation, even
    /// when a concurrent failing retry has cancelled or replaced the intent.
    pub async fn bind<T>(&self, work: impl Future<Output = T>) -> T {
        REGISTERING.scope(self.clone(), work).await
    }
    pub(in crate::store) fn verify(session: &str, intent: Option<&Intent>) -> Result<()> {
        if let Ok(matches) = REGISTERING.try_with(|r| {
            r.session_id != session
                || intent.is_some_and(|i| {
                    i.owner == r.owner_user_id
                        && i.agent == r.agent_id
                        && i.revision == r.agent_revision
                        && i.inputs == r.inputs
                })
        }) {
            ensure!(matches, "registration intent changed");
        }
        Ok(())
    }
}
impl Store {
    pub async fn registration_intent(&self, session: &str, owner: &str) -> Result<Reservation> {
        const SQL: &str = "SELECT session_id,owner_user_id,agent_id,agent_revision,inputs FROM session_policy_intents WHERE session_id=$1 AND owner_user_id=$2 AND required_policy_schema=1";
        macro_rules! read {
            ($db:expr) => {
                sql::query_as(SQL)
                    .bind(session)
                    .bind(owner)
                    .fetch_one(&$db.pool)
                    .await?
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        })
    }
    pub async fn cancel_session_policy(&self, r: &Reservation) -> Result<()> {
        const SQL: &str = "DELETE FROM session_policy_intents WHERE session_id=$1 AND owner_user_id=$2 AND agent_id=$3 AND agent_revision=$4 AND inputs=$5 AND required_policy_schema=1 AND NOT EXISTS(SELECT 1 FROM sessions WHERE id=$1)";
        macro_rules! cancel {
            ($db:expr) => {
                sql::query(SQL)
                    .bind(&r.session_id)
                    .bind(&r.owner_user_id)
                    .bind(&r.agent_id)
                    .bind(r.agent_revision)
                    .bind(&r.inputs)
                    .execute(&$db.pool)
                    .await?
                    .rows_affected()
            };
        }
        match &self.backend {
            StorageBackend::Postgres(db) => cancel!(db),
            StorageBackend::Sqlite(db) => cancel!(db),
        };
        Ok(())
    }
    /// Only during quiescent Controller startup, before accepting any writers.
    pub(in crate::store) async fn discard_abandoned_intents(&self) -> Result<()> {
        const SQL: &str = "DELETE FROM session_policy_intents WHERE required_policy_schema=1 AND NOT EXISTS(SELECT 1 FROM sessions WHERE sessions.id=session_policy_intents.session_id)";
        match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query(SQL).execute(&db.pool).await?.rows_affected()
            }
            StorageBackend::Sqlite(db) => sql::query(SQL).execute(&db.pool).await?.rows_affected(),
        };
        Ok(())
    }
    async fn pending_intent(&self, id: Option<&str>) -> Result<bool> {
        const PENDING_REGISTERED: &str = "SELECT EXISTS(SELECT 1 FROM session_policy_intents i JOIN sessions s ON s.id=i.session_id)";
        macro_rules! pending {
            ($db:expr) => {
                match id {
                    Some(session) => {
                        sql::query_scalar(PENDING_SESSION)
                            .bind(session)
                            .fetch_one(&$db.pool)
                            .await?
                    }
                    None => {
                        sql::query_scalar(PENDING_REGISTERED)
                            .fetch_one(&$db.pool)
                            .await?
                    }
                }
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => pending!(db),
            StorageBackend::Sqlite(db) => pending!(db),
        })
    }
    pub(in crate::store) async fn verify_policy_index(&self) -> Result<()> {
        // Live Agent advance also reads this index. Leave concurrent registrations intact.
        ensure!(!self.pending_intent(None).await?, "pending_policy_intent");
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as::<_, Evidence>(evidence!(
                    "round(extract(epoch FROM s.created_at) * 1000)::bigint",
                    all
                ))
                .fetch_all(&db.pool)
                .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as::<_, Evidence>(evidence!("s.created_at_ms", all))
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
                    "round(extract(epoch FROM s.created_at) * 1000)::bigint",
                    one
                ))
                .bind(session)
                .fetch_optional(&db.pool)
                .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as::<_, Evidence>(evidence!("s.created_at_ms", one))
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
        self.policy_bundle(Some(session), owner, agent, revision, inputs, false)
            .await
            .map(drop)
    }
    /// Fresh interactive selections must still be the head at reservation.
    /// Continuations intentionally use `reserve_session_policy` with historical pins.
    pub async fn reserve_head_policy(
        &self,
        session: &str,
        owner: &str,
        agent: &str,
        revision: i64,
        inputs: &[Floor],
    ) -> Result<()> {
        self.policy_bundle(Some(session), owner, agent, revision, inputs, true)
            .await
            .map(drop)
    }
    pub async fn destination_policy(&self, scope: Scope, inputs: &[Floor]) -> Result<Snapshot> {
        let (pins, rows) = self
            .policy_bundle(
                None,
                &scope.owner,
                &scope.agent,
                scope.revision,
                inputs,
                false,
            )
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
        current: bool,
    ) -> Result<(std::collections::BTreeSet<super::snapshot::Pin>, Vec<Floor>)> {
        use super::snapshot::{Pin, canonical};
        let definition = self
            .agent_revision(owner, agent, revision)
            .await?
            .context("agent_not_found")?;
        let maximum = EffectivePolicy::resolve(inputs)
            .map_err(|reason| anyhow::anyhow!("policy denied {reason:?}"))?;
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
                let mut tx = if session.is_some() {
                    $db.policy_write_tx("policy_profiles::policy_bundle").await?
                } else {
                    sql::begin(&$db.pool).await?
                };
                if current {
                    // A conditional write locks the matching row until commit on
                    // PostgreSQL and serializes against the SQLite writer too.
                    let locked=sql::query("UPDATE agents SET current_revision=current_revision WHERE owner_user_id=$1 AND id=$2 AND current_revision=$3 AND NOT archived AND alias_of IS NULL").bind(owner).bind(agent).bind(revision).execute(&mut *tx).await?;
                    ensure!(locked.rows_affected()==1,"agent_conflict");
                }
                if session.is_some() && colocated && inputs.iter().any(|f| f.kind==super::Input::RuntimeMachine && f.id=="local"){
                    // The legacy local executor is not an enrolled Machine.
                    // The sessions FK still needs a reserved, offline identity.
                    sql::query("INSERT INTO machines(id,display_name,connection_mode,platform,architecture,status) VALUES('local','Controller','local',$1,$2,'offline') ON CONFLICT(id) DO NOTHING")
                        .bind(std::env::consts::OS).bind(std::env::consts::ARCH).execute(&mut *tx).await?;
                    let compatible:bool=sql::query_scalar("SELECT EXISTS(SELECT 1 FROM machines WHERE id='local' AND connection_mode='local' AND public_key IS NULL)").fetch_one(&mut *tx).await?;
                    ensure!(compatible,"invalid local machine");
                }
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
                                ensure!(constraints.is_none() && skill.compatible(&definition.runtime,agent,&maximum)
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

impl Store {
    /// The context CAS and Agent edit contend on the same head row as creation.
    pub async fn stage_context_at_head(
        &self,
        key: &str,
        expected: Option<&serde_json::Value>,
        value: &serde_json::Value,
        owner: &str,
        agent: &str,
        revision: i64,
    ) -> Result<bool> {
        ensure!(
            key.starts_with(crate::model::settings_keys::SESSION_CONTEXT_PREFIX),
            "invalid context key"
        );
        macro_rules! stage {($db:expr,$statement:literal,$stamp:expr)=>{{
            let mut tx=$db.policy_write_tx("policy_profiles::stage_context_at_head").await?;
            let locked=sql::query("UPDATE agents SET current_revision=current_revision WHERE owner_user_id=$1 AND id=$2 AND current_revision=$3 AND NOT archived AND alias_of IS NULL").bind(owner).bind(agent).bind(revision).execute(&mut *tx).await?;
            if locked.rows_affected()!=1 {return Ok(false)}
            let saved=sql::query($statement).bind(key).bind(value).bind($stamp).bind(expected).execute(&mut *tx).await?.rows_affected()==1;
            tx.commit().await?;
            saved
        }}}
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => stage!(
                db,
                "INSERT INTO settings(key,value,updated_at) SELECT $1,$2,$3 WHERE $4::jsonb IS NULL OR EXISTS(SELECT 1 FROM settings WHERE key=$1) ON CONFLICT(key) DO UPDATE SET revision=settings.revision+1,value=excluded.value,updated_at=excluded.updated_at WHERE settings.value=$4",
                chrono::Utc::now()
            ),
            StorageBackend::Sqlite(db) => stage!(
                db,
                "INSERT INTO settings(key,value,updated_at_ms) SELECT ?1,?2,?3 WHERE ?4 IS NULL OR EXISTS(SELECT 1 FROM settings WHERE key=?1) ON CONFLICT(key) DO UPDATE SET revision=settings.revision+1,value=excluded.value,updated_at_ms=excluded.updated_at_ms WHERE settings.value=?4",
                chrono::Utc::now().timestamp_millis()
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn sqlite_mirror_and_startup_verify_the_same_frozen_evidence() -> Result<()> {
        use crate::store::{fixtures::session, session_agents::mirror_sqlite};
        let dir = tempfile::tempdir()?;
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
        store.migrate().await?;
        let id = "bound";
        store.insert_session(&session(id)).await?;
        store.insert_session(&session("legacy")).await?;
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        let incarnation = sql::query_scalar("SELECT created_at_ms FROM sessions WHERE id=$1")
            .bind(id)
            .fetch_one(&db.pool)
            .await?;
        let scope = Scope {
            owner: "local".into(),
            session: id.into(),
            placement: "hawk".into(),
            incarnation,
            agent_no: 1,
            agent: "agent".into(),
            revision: 1,
        };
        let inputs = crate::store::policy_profiles::REQUIRED
            .iter()
            .map(|&kind| Floor {
                kind,
                id: "fixture".into(),
                revision: 1,
                policy: EffectivePolicy::default(),
            })
            .collect();
        let snapshot = Snapshot::admit(scope, std::collections::BTreeSet::new(), inputs)?;
        let (digest, bytes) = snapshot.encode()?;
        store.execute_for_test("UPDATE sessions SET required_policy_schema=1,agent_session_id='native' WHERE id='bound'").await?;
        sql::query("UPDATE session_agents SET agent_id='agent',agent_revision=1,policy_digest=$1,policy_snapshot=$2 WHERE session_id='bound'")
        .bind(digest).bind(bytes).execute(&db.pool).await?;
        let read = "SELECT agent_session_id,policy_digest,policy_snapshot FROM session_agents WHERE session_id='bound'";
        let mut tx = sql::begin(&db.pool).await?;
        mirror_sqlite(&mut tx, id).await?;
        let mirrored: (String, String, String) = sql::query_as(read).fetch_one(&mut *tx).await?;
        assert_eq!(mirrored.0, "native");
        sql::rollback(tx).await?;
        store.reconcile_session_agents().await?;
        assert_eq!(
            sql::query_as::<_, (String, String, String)>(read)
                .fetch_one(&db.pool)
                .await?,
            mirrored
        );
        assert_eq!(store.frozen_policy(id).await?, Some(snapshot));
        store
            .execute_for_test(
                "UPDATE session_agents SET policy_digest='broken' WHERE session_id='bound'",
            )
            .await?;
        assert!(store.frozen_policy("legacy").await?.is_none());
        let mut tx = sql::begin(&db.pool).await?;
        mirror_sqlite(&mut tx, "legacy").await?;
        let error = mirror_sqlite(&mut tx, id).await.unwrap_err();
        sql::rollback(tx).await?;
        assert_eq!(error.to_string(), "policy mismatch");
        assert_eq!(
            store.frozen_policy(id).await.unwrap_err().to_string(),
            error.to_string()
        );
        assert_eq!(
            store
                .reconcile_session_agents()
                .await
                .unwrap_err()
                .to_string(),
            error.to_string()
        );
        Ok(())
    }
}
