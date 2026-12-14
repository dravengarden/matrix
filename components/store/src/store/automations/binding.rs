//! One verifier for execution grants. Invalid evidence is local to a revision.
//! SQL and connection failures propagate unchanged.
use super::{
    AutomationRecord, AutomationRevisionRecord,
    queries::{AUTOMATION_COLS, AutomationRow, REVISION_COLS, RevisionRow},
};
use crate::store::{
    PostgresStorage, SqliteStorage, observed_sql as sql, reader_floor::AgentRevision,
};
use anyhow::{Context as _, Result, ensure};
use cowboy_wire::automations::{
    ResolvedPlacementV1, binding::AutomationBindingV1, capture::build_canonical_bundle,
    compute_placement_bound_definition_digest,
};

#[derive(Debug)]
pub struct BindingRefused(String);
impl std::fmt::Display for BindingRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "automation_binding_refused: {}", self.0)
    }
}
impl std::error::Error for BindingRefused {}

pub fn refused(error: &anyhow::Error) -> bool {
    error.is::<BindingRefused>()
}

#[derive(sqlx::FromRow)]
struct Evidence {
    owner_user_id: String,
    digest_version: i64,
    snapshot_digest: String,
    digest: String,
    schema_version: i64,
    payload: String,
    agent_id: String,
    agent_revision: i64,
    revision_schema: i64,
    revision_payload: String,
}

fn verify(r: &AutomationRevisionRecord, row: &Evidence) -> Result<()> {
    ensure!(
        row.owner_user_id == r.owner_user_id
            && row.digest_version == 2
            && row.schema_version == 1
            && row.revision_schema == 1,
        "invalid owner or version"
    );
    let binding = AutomationBindingV1::parse(&row.payload)?;
    ensure!(
        binding.owner_user_id == r.owner_user_id
            && binding.revision_id == r.id
            && binding.automation_id == r.automation_id
            && binding.agent_id == row.agent_id
            && binding.agent_revision == row.agent_revision,
        "snapshot scope mismatch"
    );
    let agent: AgentRevision = serde_json::from_str(&row.revision_payload)?;
    ensure!(
        agent.unattended_eligible
            && agent.concurrency > 0
            && agent.runtime == binding.runtime
            && agent.backend_id == binding.backend_id
            && agent.account_id == binding.account_id
            && agent.model.is_null()
            && agent.effort.is_null()
            && agent.tools.is_empty()
            && agent.mcp_bindings.is_empty()
            && agent.skills.is_empty()
            && agent.override_policy.is_empty()
            && agent.budgets.is_empty()
            && serde_json::Value::Object(agent.placement)
                == serde_json::to_value(&binding.placement)?,
        "immutable Agent mismatch"
    );
    let captured = build_canonical_bundle(
        serde_json::from_str(&r.context_files_json)?,
        cowboy_wire::automations::spec::ValidationPolicy::default(),
    )?;
    ensure!(
        // Stored quota size also includes metadata and the operation hash.
        i64::try_from(captured.bundle_bytes)? <= r.bundle_bytes
            && captured.definition_digest == r.bundle_definition_digest
            && captured.context_tree_digest == r.context_tree_digest
            && captured.canonical_config_json == r.canonical_config_json
            && captured.prompt_text == r.prompt_text
            && captured.pinned_files
                == serde_json::from_str::<std::collections::BTreeMap<String, String>>(
                    &r.pinned_files_json
                )?
            && captured.spec.agent.execution_profile.as_str() == r.execution_profile,
        "automation capture mismatch"
    );
    let placement = ResolvedPlacementV1 {
        execution_machine_id: r.execution_machine_id.clone(),
        execution_machine_fingerprint: r.execution_machine_fingerprint.clone(),
        runtime_machine_id: r.runtime_machine_id.clone(),
        runtime_machine_fingerprint: r.runtime_machine_fingerprint.clone(),
        workspace_id: r.workspace_id.clone(),
        workspace_canonical_path: r.workspace_canonical_path.clone(),
        provider_id: r.provider_id.clone(),
        provider_account_id: r.provider_account_id.clone(),
        pinned_runtime_id: r.pinned_runtime_id.clone(),
        pinned_exec_sha256: r.pinned_exec_sha256.clone(),
    };
    binding.check_launch(&placement, &captured.spec.agent)?;
    let legacy = compute_placement_bound_definition_digest(
        &captured.definition_digest,
        &captured.context_tree_digest,
        &placement,
    );
    let (snapshot, definition) = binding.digests(&legacy)?;
    ensure!(
        snapshot == row.snapshot_digest
            && snapshot == row.digest
            && definition == r.definition_digest,
        "binding digest mismatch"
    );
    Ok(())
}

pub(super) struct PendingSnapshot {
    pub payload: String,
    pub definition: String,
    digest: String,
    agent: String,
    revision: i64,
    source: i64,
}

pub(super) fn snapshot(
    input: &super::StageRevisionInput,
    automation: &str,
    revision: &str,
    id: &str,
    number: i64,
) -> Result<PendingSnapshot> {
    let spec: cowboy_wire::automations::spec::AutomationSpecV1 =
        serde_json::from_str(&input.canonical_config_json)?;
    let backend = cowboy_provider_sdk::backend::legacy_backend(&input.provider_id)
        .context("unknown_backend")?;
    let placement = ResolvedPlacementV1 {
        execution_machine_id: input.execution_machine_id.clone(),
        execution_machine_fingerprint: input.execution_machine_fingerprint.clone(),
        runtime_machine_id: input.runtime_machine_id.clone(),
        runtime_machine_fingerprint: input.runtime_machine_fingerprint.clone(),
        workspace_id: input.workspace_id.clone(),
        workspace_canonical_path: input.workspace_canonical_path.clone(),
        provider_id: input.provider_id.clone(),
        provider_account_id: input.provider_account_id.clone(),
        pinned_runtime_id: input.pinned_runtime_id.clone(),
        pinned_exec_sha256: input.pinned_exec_sha256.clone(),
    };
    let payload=serde_json::json!({
        "schema":1,"owner_user_id":input.owner_user_id,"automation_id":automation,"revision_id":revision,
        "agent_id":id,"agent_revision":number,"backend_id":backend,"runtime":backend.split_once('.').context("unknown_backend")?.0,
        "account_id":input.provider_account_id,"placement":placement,"model":null,"effort":null,"preset":spec.agent.preset,
        "tools":[],"mcp_bindings":[],"skills":spec.agent.skills,"constraints":{},"execution_profile":spec.agent.execution_profile,
        "read_confinement":spec.agent.read_confinement,"session_mode":spec.agent.session_mode
    }).to_string();
    let binding = AutomationBindingV1::parse(&payload)?;
    binding.check_launch(&placement, &spec.agent)?;
    let (digest, definition) = binding.digests(&input.definition_digest)?;
    Ok(PendingSnapshot {
        payload,
        definition,
        digest,
        agent: id.into(),
        revision: number,
        source: number,
    })
}

fn project(original: &AgentRevision, snapshot: &PendingSnapshot) -> Result<AgentRevision> {
    original.validate()?;
    let b = AutomationBindingV1::parse(&snapshot.payload)?;
    let placement = serde_json::to_value(&b.placement)?;
    ensure!(
        original.unattended_eligible
            && original.runtime == b.runtime
            && original.backend_id == b.backend_id
            && original.account_id == b.account_id
            && original.tools.is_empty()
            && original.skills.is_empty()
            && original.mcp_bindings.is_empty()
            && original.budgets.is_empty()
            && original
                .override_policy
                .keys()
                .all(|k| matches!(k.as_str(), "preset" | "allow_session_override"))
            && (original.placement.is_empty()
                || serde_json::Value::Object(original.placement.clone()) == placement),
        "automation_binding_refused"
    );
    let mut d = original.clone();
    d.model = serde_json::Value::Null;
    d.effort = serde_json::Value::Null;
    d.override_policy.clear();
    d.placement = serde_json::from_value(placement)?;
    Ok(d)
}

macro_rules! grants {
    ($storage:ty, $db:ty, $lock:literal) => {
        impl $storage {
            pub(super) async fn project_snapshot_tx(&self,tx:&mut sqlx::Transaction<'_,$db>,input:&super::StageRevisionInput,automation:&str,revision:&str,id:&str,source:i64)->Result<PendingSnapshot> {
                let owner=&input.owner_user_id;
                let raw: String=sql::query_scalar(&format!("SELECT g.payload FROM agents a JOIN agent_revisions g ON g.owner_user_id=a.owner_user_id AND g.agent_id=a.id AND g.revision=a.current_revision WHERE a.owner_user_id=$1 AND a.id=$2 AND a.current_revision=$3 AND a.archived=FALSE AND g.schema_version=1{}",$lock))
                    .bind(owner).bind(id).bind(source).fetch_optional(&mut **tx).await?.context("agent_conflict")?;
                let original:AgentRevision=serde_json::from_str(&raw)?;
                let initial=snapshot(input,automation,revision,id,source)?;
                let projected=project(&original,&initial)?;
                if projected==original {return Ok(initial);}
                // Interactive revisions count up. Private R2 projections count down
                // from the largest integer representable by the canonical wire.
                let number:i64=sql::query_scalar("SELECT COALESCE(MIN(revision)-1,9007199254740991) FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision>=4503599627370496")
                    .bind(owner).bind(id).fetch_one(&mut **tx).await?;
                ensure!(number>=4_503_599_627_370_496 && source<4_503_599_627_370_496,"revision exhausted");
                sql::query("INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) VALUES($1,$2,$3,1,$4)")
                    .bind(owner).bind(id).bind(number).bind(serde_json::to_string(&projected)?).execute(&mut **tx).await?;
                self.index_resources(tx,owner,id,number,&projected,None).await?;
                let mut result=snapshot(input,automation,revision,id,number)?;
                result.source=source;
                Ok(result)
            }

            pub(super) async fn insert_snapshot_tx(&self,tx:&mut sqlx::Transaction<'_,$db>,revision:&str,owner:&str,s:&PendingSnapshot)->Result<()>{
                let id=crate::model::short_id::mint_m("bind");
                let row=sql::query("INSERT INTO binding_snapshots(owner_user_id,id,agent_id,agent_revision,schema_version,payload,digest)
                    SELECT owner_user_id,$2,id,$4,1,$5,$6 FROM agents WHERE owner_user_id=$1 AND id=$3 AND current_revision=$7 AND archived=FALSE")
                    .bind(owner).bind(&id).bind(&s.agent).bind(s.revision).bind(&s.payload).bind(&s.digest).bind(s.source).execute(&mut **tx).await?;
                ensure!(row.rows_affected()==1,"agent_conflict");
                sql::query("INSERT INTO automation_revision_bindings(revision_id,owner_user_id,snapshot_id,digest_version,snapshot_digest,source_agent_revision) VALUES($1,$2,$3,2,$4,$5)")
                    .bind(revision).bind(owner).bind(id).bind(&s.digest).bind(s.source).execute(&mut **tx).await?;
                self.verify_revision_tx(tx,revision).await?;
                Ok(())
            }

            pub(super) async fn verify_revision_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                id: &str,
            ) -> Result<AutomationRevisionRecord> {
                let query = format!(
                    "SELECT {REVISION_COLS} FROM automation_revisions WHERE id=$1{}",
                    $lock
                );
                let rev = sql::query_as::<_, RevisionRow>(&query)
                    .bind(id)
                    .fetch_optional(&mut **tx)
                    .await?
                    .ok_or_else(|| BindingRefused("missing revision".into()))?
                    .decode()?;
                if !self
                    .runtime_policy
                    .allows(&rev.provider_id, &rev.runtime_machine_id)
                {
                    return Err(BindingRefused("runtime placement refused".into()).into());
                }
                let side: Option<String> = sql::query_scalar(&format!(
                    "SELECT owner_user_id FROM automation_revision_bindings WHERE revision_id=$1{}",
                    $lock
                ))
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?;
                if side.is_none() && rev.definition_digest.starts_with("sha256:") {
                    return Ok(rev);
                }
                if side.as_ref() != Some(&rev.owner_user_id)
                    || !rev.definition_digest.starts_with("v2:sha256:")
                {
                    return Err(BindingRefused("missing, unexpected or unsupported binding".into()).into());
                }
                let query=format!("SELECT b.owner_user_id,b.digest_version,b.snapshot_digest,s.digest,s.schema_version,s.payload,s.agent_id,s.agent_revision,g.schema_version AS revision_schema,g.payload AS revision_payload
                    FROM automation_revision_bindings b
                    JOIN binding_snapshots s ON s.id=b.snapshot_id AND s.owner_user_id=b.owner_user_id
                    JOIN agent_revisions g ON g.owner_user_id=s.owner_user_id AND g.agent_id=s.agent_id AND g.revision=s.agent_revision
                    JOIN automations a ON a.id=$2 AND a.owner_user_id=b.owner_user_id
                    WHERE b.revision_id=$1{}",$lock);
                let row = sql::query_as::<_, Evidence>(&query)
                    .bind(id)
                    .bind(&rev.automation_id)
                    .fetch_optional(&mut **tx)
                    .await?
                    .ok_or_else(|| BindingRefused("unresolved binding".into()))?;
                verify(&rev, &row).map_err(|e| BindingRefused(e.to_string()))?;
                Ok(rev)
            }

            pub(super) async fn verify_run_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                id: &str,
            ) -> Result<()> {
                let row=sql::query_as::<_,(String,String,String,String,String,String)>(
                    "SELECT revision_id,automation_id,owner_user_id,provider_account_id,execution_machine_id,runtime_machine_id FROM automation_runs WHERE id=$1")
                    .bind(id).fetch_optional(&mut **tx).await?.context("missing run")?;
                let r = self.verify_revision_tx(tx, &row.0).await?;
                if r.automation_id != row.1
                    || r.owner_user_id != row.2
                    || r.provider_account_id.as_deref().unwrap_or("") != row.3
                    || r.execution_machine_id != row.4
                    || r.runtime_machine_id != row.5
                {
                    return Err(BindingRefused("run placement mismatch".into()).into());
                }
                Ok(())
            }

            pub(super) async fn executable_automation_revision(
                &self,
                id: &str,
            ) -> Result<Option<AutomationRevisionRecord>> {
                let mut tx = sql::begin(&self.pool).await?;
                let revision = self.verify_revision_tx(&mut tx, id).await?;
                sql::commit(tx).await?;
                Ok(Some(revision))
            }
            pub(super) async fn due_automations(
                &self,
                now_ms: i64,
                limit: i64,
            ) -> Result<Vec<AutomationRecord>> {
                let sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations \
                     WHERE state = 'active' AND circuit_open_latched = FALSE \
                       AND next_due_at_ms IS NOT NULL AND next_due_at_ms <= $1 \
                     ORDER BY next_due_at_ms ASC,id ASC LIMIT 32 OFFSET $2"
                );

                let mut offset = 0_i64;
                let mut accepted = Vec::new();
                let wanted = usize::try_from(limit.clamp(1, 200))?;
                loop {
                    let rows = sql::query_as::<_, AutomationRow>(&sql)
                        .bind(now_ms)
                        .bind(offset)
                        .fetch_all(&self.pool)
                        .await?;
                    let count = rows.len();
                    for row in rows {
                        let item = row.decode()?;
                        let Some(revision) = item.active_revision_id.as_deref() else {
                            continue;
                        };
                        if self.grantable(revision, None).await? {
                            accepted.push(item);
                            if accepted.len() == wanted {
                                return Ok(accepted);
                            }
                        }
                    }
                    if count < 32 {
                        return Ok(accepted);
                    }
                    offset += 32;
                }
            }

            pub(super) async fn earliest_automation_wake_ms(
                &self,
                dispatch_enabled: bool,
            ) -> Result<Option<i64>> {
                if !dispatch_enabled {
                    return Ok(None);
                }
                let rows=sql::query_as::<_,(String,i64,Option<String>)>(
                    "SELECT revision_id, CAST(0 AS BIGINT) AS wake,id AS run_id FROM automation_runs WHERE state='admitted'
                     UNION ALL SELECT active_revision_id,next_due_at_ms,NULL FROM automations WHERE state='active' AND circuit_open_latched=FALSE AND next_due_at_ms IS NOT NULL AND active_revision_id IS NOT NULL
                     UNION ALL SELECT revision_id,deferred_until_ms,id FROM automation_runs WHERE state IN ('deferred_quota','deferred_capacity') AND deferred_until_ms IS NOT NULL ORDER BY wake,revision_id"
                ).fetch_all(&self.pool).await?;
                let mut retry = None;
                for (revision, wake, run) in rows {
                    if self.grantable(&revision, run.as_deref()).await? {
                        return Ok(Some(retry.map_or(wake, |r: i64| r.min(wake))));
                    }
                    retry = Some(chrono::Utc::now().timestamp_millis().saturating_add(30000));
                }
                Ok(retry)
            }

            pub(super) async fn grantable(&self, revision: &str, run: Option<&str>) -> Result<bool> {
                let mut tx = sql::begin(&self.pool).await?;
                let decision = if let Some(run) = run {
                    self.verify_run_tx(&mut tx, run).await
                } else {
                    self.verify_revision_tx(&mut tx, revision).await.map(|_| ())
                };
                match decision {
                    Ok(_) => {
                        sql::commit(tx).await?;
                        Ok(true)
                    }
                    Err(error) if refused(&error) => {
                        sql::rollback(tx).await?;
                        tracing::warn!(%revision,%error,"skipping refused automation");
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }
}
grants!(PostgresStorage, sqlx::Postgres, " FOR SHARE");
grants!(SqliteStorage, sqlx::Sqlite, "");
