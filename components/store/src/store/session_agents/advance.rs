//! Test fixtures for stores with historical multi-agent sessions.
use super::super::{
    Store, observed_sql as sql,
    provider_accounts::{Receipt, Registry},
};
use crate::provider_account::ProviderAccountId;
use crate::session_agent_key::SessionAgentKey;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
mod policy;
pub use policy::Resolver;
use policy::Verified;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRef {
    pub agent_no: u32,
    pub provider: String,
    pub provider_account_id: String,
}

/// Full target projection (retired agents can be reactivated).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub identity: AgentRef,
    pub version: String,
    pub digest: String,
    pub auth_generation: Option<i64>,
    pub behavior: Option<Value>,
    pub preferences: Value,
    pub binding: Option<Value>,
    pub native: Option<String>,
}

// R2 will validate the Machine receipt before admitting this store operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitProof {
    pub tree_exited: bool,
    pub stops_settled: bool,
    pub admission_released: bool,
}
impl ExitProof {
    fn complete(&self) -> bool {
        self.tree_exited && self.stops_settled && self.admission_released
    }
}

/// The commit adds a row to `events`, which a moved session no longer uses. A
/// move waits for an advance that has begun.
const MOVED_AWAY: &str =
    "SELECT EXISTS(SELECT 1 FROM settings WHERE key='transcript_ledger:session:'||$1)";

async fn registry_of(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner: Option<&str>,
) -> Result<Registry> {
    let registry: Option<String> =
        sql::query_scalar("SELECT value FROM provider_account_registries WHERE owner_user_id=$1")
            .bind(owner)
            .fetch_optional(&mut **tx)
            .await?;
    let registry = registry.as_deref().map(serde_json::from_str).transpose()?;
    Ok(registry.unwrap_or_default())
}

/// The operations that can be of one of these accounts. One of another account can come from
/// a newer release or be damaged, and says nothing here. A damaged one does not name its
/// account, so no revocation of these accounts may be missing among the others.
async fn operations_of(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner: &str,
    accounts: &[&str],
) -> Result<Vec<(String, Receipt)>> {
    let rows: Vec<(String, String)> = sql::query_as(
        "SELECT operation_id,result FROM provider_account_operations WHERE owner_user_id=$1",
    )
    .bind(owner)
    .fetch_all(&mut **tx)
    .await?;
    let mut operations = Vec::<(String, Receipt)>::new();
    let mut damaged = false;
    for (operation, json) in rows {
        let Ok(receipt) = serde_json::from_str::<Value>(&json) else {
            tracing::error!(owner, operation, "an account operation cannot be read");
            damaged = true;
            continue;
        };
        let account = receipt["account_id"].as_str();
        if account.is_none_or(|account| accounts.contains(&account)) {
            operations.push((operation, serde_json::from_value(receipt)?));
        }
    }
    if damaged {
        let found = |account: &ProviderAccountId| {
            let mut all = operations.iter();
            all.any(|(_, one)| &one.account_id == account && one.revocation.is_some())
        };
        let registry = registry_of(tx, Some(owner)).await?;
        let missing = registry.accounts.iter().any(|account| {
            account.revoking && accounts.contains(&account.id.as_str()) && !found(&account.id)
        });
        ensure!(!missing, "account revocation unreadable");
    }
    Ok(operations)
}

async fn ensure_native_is_free(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &SessionAgentKey,
    number: i32,
    native: &str,
) -> Result<()> {
    let foreign:bool=sql::query_scalar("SELECT EXISTS(SELECT 1 FROM session_agents WHERE session_id=$1 AND agent_no<>$2 AND agent_session_id=$3 UNION ALL SELECT 1 FROM session_native_conversations WHERE session_id=$1 AND agent_no<>$2 AND native_conversation_id=$3)")
                    .bind(key.session_id()).bind(number).bind(native).fetch_one(&mut **tx).await?;
    ensure!(!foreign, "native conversation belongs to another agent");
    let fence: Option<Value> = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
        .bind(format!("session_cleared_native:{}", key.session_id()))
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(fence) = fence {
        let ids: Vec<String> = serde_json::from_value(fence)?;
        ensure!(
            !ids.iter().any(|id| id == native),
            "native conversation was cleared"
        );
    }
    Ok(())
}

#[allow(clippy::too_many_lines, clippy::type_complexity)]
async fn plan_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &SessionAgentKey,
    op: &str,
    from: &AgentRef,
    to: &AgentRef,
    target: Option<&Target>,
    policy: Option<&Verified>,
) -> Result<()> {
    let required: Option<i64> =
        sql::query_scalar("SELECT required_policy_schema FROM sessions WHERE id=$1")
            .bind(key.session_id())
            .fetch_one(&mut **tx)
            .await?;
    ensure!(required == policy.map(|_| 1), "advance policy required");
    if let Some(proof) = policy {
        let (digest,raw):(String,String)=sql::query_as("SELECT policy_digest,policy_snapshot FROM session_agents WHERE session_id=$1 AND agent_no=$2 AND state='active'").bind(key.session_id()).bind(i32::try_from(key.agent_no())?).fetch_one(&mut **tx).await?;
        ensure!((digest, raw) == proof.source, "active policy changed");
    }
    ensure!(
        key.agent_no() == from.agent_no && from.agent_no != to.agent_no && to.agent_no > 0,
        "advance identity mismatch"
    );
    let active_uninstalls = sql::query_scalar::<_, String>("SELECT p.plugin_id FROM plugin_uninstall_operations p JOIN sessions s ON s.machine_id=p.machine_id WHERE s.id=$1 AND p.phase NOT IN ('completed','compensated','aborted')").bind(key.session_id()).fetch_all(&mut **tx).await?;
    ensure!(
        !active_uninstalls
            .iter()
            .any(|p| p == &from.provider || p == &to.provider),
        "Plugin uninstall pending"
    );
    let pending: i64 = sql::query_scalar("SELECT COUNT(*) FROM session_agent_advances WHERE session_id=$1 AND operation_id<>$2 AND phase NOT IN ('committed','aborted')").bind(key.session_id()).bind(op).fetch_one(&mut **tx).await?;
    ensure!(pending == 0, "another advance pending");
    let current: (i32,String,String) = sql::query_as("SELECT agent_no,provider,provider_account_id FROM session_agents WHERE session_id=$1 AND state='active'").bind(key.session_id()).fetch_one(&mut **tx).await?;
    ensure!(
        current
            == (
                i32::try_from(from.agent_no)?,
                from.provider.clone(),
                from.provider_account_id.clone()
            ),
        "advance source changed"
    );
    let (owner, placement): (Option<String>, Option<Value>) =
        sql::query_as("SELECT owner_user_id,execution_binding FROM sessions WHERE id=$1")
            .bind(key.session_id())
            .fetch_one(&mut **tx)
            .await?;
    if let Some(placement) = placement {
        let binding = crate::execution_environment::ExecutionBinding::from_record(placement);
        ensure!(
            binding.decode().is_ok() || binding.colocated().is_some(),
            "unresolved execution placement prevents agent advance"
        );
    }
    if let Some(owner) = owner {
        for (_, receipt) in operations_of(tx, &owner, &[&to.provider_account_id]).await? {
            ensure!(
                receipt.revocation_completed
                    || receipt.account_id.as_str() != to.provider_account_id
                    || receipt.revocation.is_none(),
                "target account revocation pending"
            );
        }
    }
    let marked: bool = sql::query_scalar(MOVED_AWAY)
        .bind(key.session_id())
        .fetch_one(&mut **tx)
        .await?;
    ensure!(
        !marked,
        "transcript_in_ledger: a session whose transcript has moved cannot change its agent yet"
    );
    let mut to_json = serde_json::to_value(to)?;
    if let Some(proof) = policy {
        to_json["policy"] = serde_json::json!(proof.destination.0);
        to_json["policy_snapshot"] = serde_json::json!(proof.destination.1);
    }
    if let Some(target) = target {
        ensure!(target.identity == *to, "advance target identity mismatch");
        let retained:Option<(String,String,String,Option<String>,Option<i64>)> = sql::query_as("SELECT state,provider,provider_account_id,agent_session_id,uninstalled_at_ms FROM session_agents WHERE session_id=$1 AND agent_no=$2")
                    .bind(key.session_id()).bind(i32::try_from(to.agent_no)?).fetch_optional(&mut **tx).await?;
        if let Some((state, provider, account, native, uninstalled)) = retained {
            ensure!(
                state == "retired"
                    && provider == to.provider
                    && account == to.provider_account_id
                    && native == target.native
                    && uninstalled.is_none(),
                "advance target changed"
            );
        }
        if let Some(native) = &target.native {
            ensure_native_is_free(tx, key, i32::try_from(to.agent_no)?, native).await?;
        }
        to_json["target"] = serde_json::to_value(target)?;
    }
    let stamp = chrono::Utc::now().timestamp_millis();
    sql::query("INSERT INTO session_agent_advances(session_id,operation_id,from_agent,to_agent,phase,created_at_ms,updated_at_ms) VALUES ($1,$2,$3,$4,'planned',$5,$5) ON CONFLICT(session_id,operation_id) DO NOTHING")
                .bind(key.session_id()).bind(op).bind(serde_json::to_value(from)?).bind(&to_json).bind(stamp).execute(&mut **tx).await?;
    let (old_from,old_to): (Value,Value) = sql::query_as("SELECT from_agent,to_agent FROM session_agent_advances WHERE session_id=$1 AND operation_id=$2").bind(key.session_id()).bind(op).fetch_one(&mut **tx).await?;
    ensure!(
        old_from == serde_json::to_value(from)? && old_to == to_json,
        "operation reused"
    );
    Ok(())
}

async fn phase_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &SessionAgentKey,
    op: &str,
    from: &str,
    to: &str,
    receipt: Option<&ExitProof>,
    machine_receipt: Option<&Value>,
) -> Result<()> {
    let allowed = matches!(
        (from, to),
        ("planned", "stop_requested" | "aborted")
            | ("stop_requested", "machine_advanced" | "abort_requested")
            | ("abort_requested", "machine_advanced" | "aborted")
    );
    ensure!(allowed, "invalid advance transition");
    if to == "stop_requested" {
        // Nothing was asked of the Machine yet. It would start an agent of an account that
        // is off, so this advance can only be aborted.
        let (owner,target): (Option<String>,Value)=sql::query_as("SELECT COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END),a.to_agent FROM session_agent_advances a JOIN sessions s ON s.id=a.session_id WHERE a.session_id=$1 AND a.operation_id=$2").bind(key.session_id()).bind(op).fetch_one(&mut **tx).await?;
        let registry = registry_of(tx, owner.as_deref()).await?;
        ensure!(
            !registry
                .accounts
                .iter()
                .any(|account| account.revoking
                    && target["provider_account_id"] == account.id.as_str()),
            "target account revocation pending"
        );
    }
    ensure!(
        to != "machine_advanced" || receipt.is_some_and(ExitProof::complete),
        "incomplete exit proof"
    );
    let mut receipt = receipt.map(serde_json::to_value).transpose()?;
    if let (Some(value), Some(machine)) = (&mut receipt, machine_receipt) {
        value["machine_receipt"] = machine.clone();
    }
    let result=sql::query("UPDATE session_agent_advances SET phase=$4,receipt=$5,updated_at_ms=$6 WHERE session_id=$1 AND operation_id=$2 AND phase=$3")
                .bind(key.session_id()).bind(op).bind(from).bind(to).bind(receipt).bind(chrono::Utc::now().timestamp_millis()).execute(&mut **tx).await?;
    ensure!(result.rows_affected() == 1, "advance phase changed");
    Ok(())
}

/// The revocations of both accounts learn that `from` has ended. A finished change must not
/// give the session an agent of an account that is being revoked.
async fn note_in_revocations(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &SessionAgentKey,
    owner: &str,
    from: &AgentRef,
    to: &AgentRef,
) -> Result<()> {
    let accounts = [&*from.provider_account_id, &*to.provider_account_id];
    for (operation, mut receipt) in operations_of(tx, owner, &accounts).await? {
        // The revocation came later and waits for the end of this advance.
        let waits = receipt
            .revocation
            .as_ref()
            .is_some_and(|plan| plan.agents_unknown().any(|id| id == key.session_id()));
        ensure!(
            waits
                || receipt.revocation_completed
                || receipt.account_id.as_str() != to.provider_account_id
                || receipt.revocation.is_none(),
            "target account revocation pending"
        );
        if !receipt.revocation_completed
            && receipt.account_id.as_str() == from.provider_account_id
            && receipt.revocation.as_ref().is_some_and(|plan| {
                plan.sessions.iter().any(|target| {
                    target.session_id == key.session_id()
                        && target.agent_nos.contains(&from.agent_no)
                })
            })
        {
            // The agents of the other ones can be in the ledger.
            if let Some(plan) = &mut receipt.revocation {
                plan.sessions
                    .retain(|target| target.session_id == key.session_id());
            }
            let here = crate::store::session_marks::agents::Moved::default();
            crate::store::provider_accounts::revocation::agent_stops::capture_retired_sqlite(
                tx, owner, &operation, &receipt, &here,
            )
            .await?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn commit_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &SessionAgentKey,
    op: &str,
    target: &Target,
    policy: Option<&Verified>,
) -> Result<()> {
    let required: Option<i64> =
        sql::query_scalar("SELECT required_policy_schema FROM sessions WHERE id=$1")
            .bind(key.session_id())
            .fetch_one(&mut **tx)
            .await?;
    ensure!(required == policy.map(|_| 1), "advance policy required");
    if let Some(proof) = policy {
        let (digest,raw):(String,String)=sql::query_as("SELECT policy_digest,policy_snapshot FROM session_agents WHERE session_id=$1 AND agent_no=$2 AND state='active'").bind(key.session_id()).bind(i32::try_from(key.agent_no())?).fetch_one(&mut **tx).await?;
        ensure!((digest, raw) == proof.source, "active policy changed");
    }
    let (from,to,phase,receipt): (Value,Value,String,Option<Value>)=sql::query_as("SELECT from_agent,to_agent,phase,receipt FROM session_agent_advances WHERE session_id=$1 AND operation_id=$2").bind(key.session_id()).bind(op).fetch_one(&mut **tx).await?;
    let from: AgentRef = serde_json::from_value(from)?;
    if let Some(persisted) = to.get("target") {
        ensure!(
            serde_json::from_value::<Target>(persisted.clone())? == *target,
            "advance target projection changed"
        );
    }
    if let Some(proof) = policy {
        ensure!(
            to["policy"] == proof.destination.0 && to["policy_snapshot"] == proof.destination.1,
            "advance policy changed"
        );
    }
    let to: AgentRef = serde_json::from_value(to)?;
    ensure!(
        from.agent_no == key.agent_no() && to == target.identity,
        "advance identity mismatch"
    );
    if phase == "committed" {
        return Ok(());
    }
    let marked: bool = sql::query_scalar(MOVED_AWAY)
        .bind(key.session_id())
        .fetch_one(&mut **tx)
        .await?;
    ensure!(
        !marked,
        "transcript_in_ledger: a session whose transcript has moved cannot change its agent yet"
    );
    ensure!(phase == "machine_advanced", "advance not confirmed");
    let receipt = receipt.ok_or_else(|| anyhow::anyhow!("exit proof missing"))?;
    ensure!(
        serde_json::from_value::<ExitProof>(receipt.clone())?.complete(),
        "incomplete exit proof"
    );
    let stamp = chrono::Utc::now().timestamp_millis();
    let seq: i64=sql::query_scalar("UPDATE sessions SET next_seq=CASE WHEN next_seq=0 THEN 2 ELSE next_seq+1 END WHERE id=$1 RETURNING next_seq-1").bind(key.session_id()).fetch_one(&mut **tx).await?;
    let number = i32::try_from(to.agent_no)?;
    // Retired rows are authoritative, including NULL written by Full
    // Clear. The caller may attest the retained value, not replace it.
    let retained: Option<(Option<String>,)> = sql::query_as(
        "SELECT agent_session_id FROM session_agents WHERE session_id=$1 AND agent_no=$2",
    )
    .bind(key.session_id())
    .bind(number)
    .fetch_optional(&mut **tx)
    .await?;
    let native = match retained {
        Some((native,)) => {
            ensure!(
                native == target.native,
                "advance target native identity changed"
            );
            native
        }
        None => target.native.clone(),
    };
    if let Some(native) = &native {
        ensure_native_is_free(tx, key, number, native).await?;
    }
    let retired=sql::query("UPDATE session_agents SET state='retired',retired_at_ms=$3,exit_evidence=$4 WHERE session_id=$1 AND agent_no=$2 AND state='active' AND provider=$5 AND provider_account_id=$6")
                .bind(key.session_id()).bind(i32::try_from(key.agent_no())?).bind(stamp).bind(&receipt).bind(&from.provider).bind(&from.provider_account_id).execute(&mut **tx).await?;
    ensure!(retired.rows_affected() == 1, "advance source changed");
    let owner: Option<String> = sql::query_scalar("SELECT owner_user_id FROM sessions WHERE id=$1")
        .bind(key.session_id())
        .fetch_one(&mut **tx)
        .await?;
    if let Some(owner) = owner {
        note_in_revocations(tx, key, &owner, &from, &to).await?;
    }

    let inserted=sql::query("INSERT INTO session_agents(session_id,agent_no,state,provider,provider_account_id,provider_version,provider_generation_digest,provider_auth_generation,provider_behavior,config_preferences,execution_binding,agent_session_id,created_at_ms) VALUES ($1,$2,'active',$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT(session_id,agent_no) DO UPDATE SET state='active',retired_at_ms=NULL,exit_evidence=NULL,provider_version=excluded.provider_version,provider_generation_digest=excluded.provider_generation_digest,provider_auth_generation=excluded.provider_auth_generation,provider_behavior=excluded.provider_behavior,config_preferences=excluded.config_preferences,execution_binding=excluded.execution_binding,agent_session_id=excluded.agent_session_id WHERE session_agents.state='retired' AND session_agents.uninstalled_at_ms IS NULL AND session_agents.provider=excluded.provider AND session_agents.provider_account_id=excluded.provider_account_id")
                .bind(key.session_id()).bind(i32::try_from(to.agent_no)?).bind(&to.provider).bind(&to.provider_account_id).bind(&target.version).bind(&target.digest).bind(target.auth_generation).bind(&target.behavior).bind(&target.preferences).bind(&target.binding).bind(&native).bind(stamp).execute(&mut **tx).await?;
    ensure!(inserted.rows_affected() == 1, "advance target changed");
    if let Some(proof) = policy {
        let written=sql::query("UPDATE session_agents SET agent_id=$3,agent_revision=$4,backend_id=$5,policy_digest=$6,policy_snapshot=$7 WHERE session_id=$1 AND agent_no=$2 AND state='active' AND ((policy_digest IS NULL AND policy_snapshot IS NULL AND agent_id IS NULL) OR (policy_digest=$6 AND policy_snapshot=$7 AND agent_id=$3 AND agent_revision=$4))")
                .bind(key.session_id()).bind(number).bind(&proof.agent).bind(proof.revision).bind(&proof.backend).bind(&proof.destination.0).bind(&proof.destination.1).execute(&mut **tx).await?;
        ensure!(written.rows_affected() == 1, "destination policy changed");
    }
    sql::query("UPDATE sessions SET provider=$2,provider_account_id=$3,provider_version=$4,provider_generation_digest=$5,provider_auth_generation=$6,provider_behavior=$7,config_preferences=$8,execution_binding=$9,agent_session_id=$10 WHERE id=$1")
                .bind(key.session_id()).bind(&to.provider).bind(&to.provider_account_id).bind(&target.version).bind(&target.digest).bind(target.auth_generation).bind(&target.behavior).bind(&target.preferences).bind(&target.binding).bind(&native).execute(&mut **tx).await?;
    sql::query(
        "INSERT INTO session_agent_segments(session_id,start_seq,agent_no) VALUES ($1,$2,$3)",
    )
    .bind(key.session_id())
    .bind(seq)
    .bind(i32::try_from(to.agent_no)?)
    .execute(&mut **tx)
    .await?;
    let payload = serde_json::json!({"kind":"update","update":{"sessionUpdate":crate::context_rollover::AGENT_SWITCH_UPDATE,"at":stamp,"before":seq,"fromAgent":from.agent_no,"toAgent":to.agent_no,"provider":to.provider,"providerAccountId":to.provider_account_id,"resumesNative":native.is_some()}});
    sql::query("INSERT INTO events(session_id,seq,ts_ms,payload) VALUES ($1,$2,$3, $4)")
        .bind(key.session_id())
        .bind(seq)
        .bind(stamp)
        .bind(payload)
        .execute(&mut **tx)
        .await?;
    sql::query("UPDATE session_agent_advances SET phase='committed',updated_at_ms=$3 WHERE session_id=$1 AND operation_id=$2").bind(key.session_id()).bind(op).bind(stamp).execute(&mut **tx).await?;
    Ok(())
}

macro_rules! write {
    ($name:ident, $pg:ident, $sqlite:ident, $($arg:ident: $ty:ty),*) => {
        impl Store {
            async fn $name(&self, $($arg:$ty),*) -> Result<()> {
                {
let db = self.sqlite();
let mut tx=sql::immediate(&db.pool,"session_agents::advance").await?;
                    $sqlite(&mut tx,$($arg),*).await?;
                    sql::commit(tx).await?;
}
                Ok(())
            }
        }
    }
}
write!(plan_agent_advance_inner,plan_pg,plan_sqlite,key:&SessionAgentKey,op:&str,from:&AgentRef,to:&AgentRef,target:Option<&Target>,policy:Option<&Verified>);
write!(phase_agent_advance_inner,phase_pg,phase_sqlite,key:&SessionAgentKey,op:&str,from:&str,to:&str,receipt:Option<&ExitProof>,machine_receipt:Option<&Value>);
write!(commit_verified,commit_pg,commit_sqlite,key:&SessionAgentKey,op:&str,target:&Target,policy:Option<&Verified>);

#[derive(Debug, Clone)]
pub struct AdvanceRecord {
    policy: Option<(String, String)>,
    pub from: AgentRef,
    pub target: Target,
    pub phase: String,
    pub receipt: Option<Value>,
}

impl Store {
    pub async fn plan_agent_advance(
        &self,
        key: &SessionAgentKey,
        op: &str,
        from: &AgentRef,
        to: &AgentRef,
    ) -> Result<()> {
        self.plan_agent_advance_inner(key, op, from, to, None, None)
            .await
    }

    pub async fn plan_agent_advance_target(
        &self,
        key: &SessionAgentKey,
        op: &str,
        from: &AgentRef,
        target: &Target,
    ) -> Result<()> {
        let planned = if self.frozen_policy(key.session_id()).await?.is_some() {
            self.load_agent_advance(key.session_id(), op)
                .await?
                .map(|p| {
                    p.policy
                        .ok_or_else(|| anyhow::anyhow!("missing planned policy"))
                })
                .transpose()?
        } else {
            None
        };
        let proof = self.verify_advance(key, target, planned).await?;
        self.plan_agent_advance_inner(
            key,
            op,
            from,
            &target.identity,
            Some(target),
            proof.as_ref(),
        )
        .await
    }

    pub async fn phase_agent_advance(
        &self,
        key: &SessionAgentKey,
        op: &str,
        from: &str,
        to: &str,
        proof: Option<&ExitProof>,
    ) -> Result<()> {
        self.phase_agent_advance_inner(key, op, from, to, proof, None)
            .await
    }

    pub async fn load_agent_advance(
        &self,
        session: &str,
        op: &str,
    ) -> Result<Option<AdvanceRecord>> {
        let query = "SELECT from_agent,to_agent,phase,receipt FROM session_agent_advances WHERE session_id=$1 AND operation_id=$2";
        let row: Option<(Value, Value, String, Option<Value>)> = sql::query_as(query)
            .bind(session)
            .bind(op)
            .fetch_optional(&self.sqlite().pool)
            .await?;
        let Some((from, to, phase, receipt)) = row else {
            return Ok(None);
        };
        let target = to
            .get("target")
            .ok_or_else(|| anyhow::anyhow!("advance target projection missing"))?;
        Ok(Some(AdvanceRecord {
            policy: to["policy"]
                .as_str()
                .zip(to["policy_snapshot"].as_str())
                .map(|(digest, raw)| (digest.to_owned(), raw.to_owned())),
            from: serde_json::from_value(from)?,
            target: serde_json::from_value(target.clone())?,
            phase,
            receipt,
        }))
    }
}
