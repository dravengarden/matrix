//! Stop evidence does not authorize a session or establish native logout.
#![allow(dead_code)] // Account-wide lifecycle admission remains gated.
use super::super::{ProviderAccountId, Receipt, Registry, Store};
use crate::session_agent_key::SessionAgentKey;
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub account_id: ProviderAccountId,
    pub session_id: String,
    pub machine_id: String,
    pub recipient_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_exit: Option<crate::provider_account::WorkerExitObservation>,
}

impl Evidence {
    pub fn require_transition_stop(&self, operation: &str) -> Result<()> {
        self.require_tree_exit()?;
        let command = crate::session_agent_key::account_stop_command_id(
            &format!("migration:{operation}"),
            &SessionAgentKey::new(
                &self.session_id,
                self.tree_exit
                    .as_ref()
                    .unwrap()
                    .request
                    .agent_no
                    .unwrap_or(1),
            ),
            &self.account_id,
        );
        anyhow::ensure!(
            self.tree_exit
                .as_ref()
                .and_then(|tree| tree.request.stop_command_id.as_ref())
                == Some(&command),
            "transition_stop_command_mismatch"
        );
        Ok(())
    }
    pub fn require_tree_exit(&self) -> Result<()> {
        let tree = self
            .tree_exit
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("session_tree_exit_unconfirmed"))?;
        anyhow::ensure!(
            tree.request.account_id == self.account_id
                && tree.request.session_id == self.session_id
                && tree.request.agent_no.unwrap_or(1) > 0
                && !tree.launch_id.is_nil(),
            "session_tree_exit_scope_mismatch"
        );
        Ok(())
    }
}

/// Immutable stop identity must match; the only permitted strengthening is a
/// scoped tree-exit observation. A rollback writer may have either copy.
fn strongest_evidence(a: &Evidence, b: &Evidence) -> Result<Evidence> {
    let mut same = a.clone();
    same.tree_exit.clone_from(&b.tree_exit);
    anyhow::ensure!(&same == b, "stop_evidence_conflict");
    match (&a.tree_exit, &b.tree_exit) {
        (Some(a_tree), Some(b_tree)) => {
            anyhow::ensure!(a_tree == b_tree, "stop_evidence_conflict");
            a.require_tree_exit()?;
            Ok(a.clone())
        }
        (Some(_), None) => {
            a.require_tree_exit()?;
            Ok(a.clone())
        }
        (None, Some(_)) => {
            b.require_tree_exit()?;
            Ok(b.clone())
        }
        (None, None) => Ok(a.clone()),
    }
}

impl Store {
    /// Queue an idempotent stop while account and enrollment admission is
    /// locked. The callback must check the live runtime and must not await or
    /// reenter Store. A commit error after enqueue is an unknown outcome.
    pub async fn dispatch_provider_account_stop<T: Send>(
        &self,
        owner: &str,
        operation: &str,
        scope: &Evidence,
        enqueue: impl FnOnce() -> Result<T> + Send,
    ) -> Result<T> {
        self.dispatch_provider_account_agent_stop(
            owner,
            operation,
            &SessionAgentKey::new(&scope.session_id, 1),
            scope,
            enqueue,
        )
        .await
    }

    pub async fn dispatch_provider_account_agent_stop<T: Send>(
        &self,
        owner: &str,
        operation: &str,
        key: &SessionAgentKey,
        scope: &Evidence,
        enqueue: impl FnOnce() -> Result<T> + Send,
    ) -> Result<T> {
        let mut enqueue = Some(enqueue);
        let mut out: Option<T> = None;
        let mut run = || {
            out = Some(enqueue.take().expect("enqueue invoked once")()?);
            Ok(())
        };
        self.dispatch_provider_account_stop_inner(owner, operation, key, scope, &mut run)
            .await?;
        Ok(out.expect("dispatch_provider_account_stop produced output"))
    }

    async fn dispatch_provider_account_stop_inner(
        &self,
        owner: &str,
        operation: &str,
        key: &SessionAgentKey,
        scope: &Evidence,
        enqueue: &mut (dyn FnMut() -> Result<()> + Send),
    ) -> Result<()> {
        anyhow::ensure!(
            !scope.account_id.is_default() && key.session_id() == scope.session_id,
            "stop_scope_mismatch"
        );
        let agent_no = i32::try_from(key.agent_no())?;
        {
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::stops", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
            .bind(owner).execute(&mut *tx)).await?;
            anyhow::ensure!(locked.rows_affected() == 1, "account_unavailable");
            let value: String = sql::query_scalar("SELECT result FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
            .bind(owner).bind(operation).fetch_one(&mut *tx).await?;
            let receipt: Receipt = serde_json::from_str(&value)?;
            anyhow::ensure!(
                receipt.account_id == scope.account_id
                    && receipt
                        .revocation
                        .as_ref()
                        .is_some_and(|plan| plan.sessions.iter().any(|target| target
                            .agent_nos
                            .contains(&u32::try_from(agent_no).unwrap_or(0))
                            && target.session_id == scope.session_id
                            && target.machine_id.as_ref() == Some(&scope.machine_id))),
                "stop_scope_mismatch"
            );
            let value: String = sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
            let registry: Registry = serde_json::from_str(&value)?;
            anyhow::ensure!(
                registry
                    .accounts
                    .iter()
                    .any(|account| account.id == scope.account_id
                        && account.revoking
                        && !account.enabled),
                "account_not_revoking"
            );
            let machine = sql::query(
                "UPDATE machines SET encryption_public_key=encryption_public_key WHERE id=$1 AND \
            revoked_at_ms IS NULL",
            )
            .bind(&scope.machine_id)
            .execute(&mut *tx)
            .await?;
            anyhow::ensure!(machine.rows_affected() == 1, "machine_unavailable");
            let key: Option<String> =
                sql::query_scalar("SELECT encryption_public_key FROM machines WHERE id=$1")
                    .bind(&scope.machine_id)
                    .fetch_one(&mut *tx)
                    .await?;
            anyhow::ensure!(
                key.is_some_and(
                    |key| crate::digest::hex_sha256(key.as_bytes()) == scope.recipient_fingerprint
                ),
                "machine_enrollment_changed"
            );
            let active: Option<i32> = sql::query_scalar("SELECT agent_no FROM session_agents WHERE session_id=$1 AND state='active' AND provider_account_id=$2").bind(&scope.session_id).bind(scope.account_id.as_str()).fetch_optional(&mut *tx).await?;
            let any_agent: bool = sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM session_agents WHERE session_id=$1)",
            )
            .bind(&scope.session_id)
            .fetch_one(&mut *tx)
            .await?;
            let legacy_only = receipt.revocation.as_ref().is_some_and(|plan| {
                plan.sessions
                    .iter()
                    .any(|target| target.session_id == scope.session_id && target.agent_nos == [1])
            });
            anyhow::ensure!(
                active == Some(agent_no) || agent_no == 1 && !any_agent && legacy_only,
                "stop_requires_current_agent_protocol_73"
            );
            enqueue()?;
            sql::commit(tx).await?;
        };
        Ok(())
    }

    /// Historical read only, including after enrollment changes. Never use this
    /// receipt to authorize dispatch to a currently enrolled Machine.
    pub async fn provider_account_stop(
        &self,
        owner: &str,
        operation: &str,
        session: &str,
    ) -> Result<Option<Evidence>> {
        let query = "SELECT value FROM provider_account_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3";
        let value: Option<String> = sql::query_scalar(query)
            .bind(owner)
            .bind(operation)
            .bind(session)
            .fetch_optional(&self.sqlite().pool)
            .await?;
        Ok(value
            .map(|value| serde_json::from_str(&value))
            .transpose()?)
    }

    /// Call only after the scoped transport reports Stopped. The synchronous
    /// callback must revalidate that result's authenticated live connection;
    /// it runs after validation reads under owner and Machine locks. It must not
    /// await or reenter Store. Identical historical evidence is idempotent even
    /// after enrollment changes, without invoking the admission callback.
    pub async fn record_provider_account_stop(
        &self,
        owner: &str,
        operation: &str,
        evidence: &Evidence,
        connection_is_current: impl FnOnce() -> bool + Send,
    ) -> Result<Evidence> {
        self.record_provider_account_agent_stop(
            owner,
            operation,
            &SessionAgentKey::new(&evidence.session_id, 1),
            evidence,
            connection_is_current,
        )
        .await
    }

    pub async fn record_provider_account_agent_stop(
        &self,
        owner: &str,
        operation: &str,
        key: &SessionAgentKey,
        evidence: &Evidence,
        connection_is_current: impl FnOnce() -> bool + Send,
    ) -> Result<Evidence> {
        let mut check = Some(connection_is_current);
        let mut run = || check.take().expect("connection_is_current invoked once")();
        self.record_provider_account_stop_inner(owner, operation, key, evidence, &mut run)
            .await
    }

    async fn record_provider_account_stop_inner(
        &self,
        owner: &str,
        operation: &str,
        key: &SessionAgentKey,
        evidence: &Evidence,
        connection_is_current: &mut (dyn FnMut() -> bool + Send),
    ) -> Result<Evidence> {
        anyhow::ensure!(
            !evidence.account_id.is_default() && key.session_id() == evidence.session_id,
            "stop_scope_mismatch"
        );
        let agent_no = i32::try_from(key.agent_no())?;
        anyhow::ensure!(
            evidence
                .tree_exit
                .as_ref()
                .is_none_or(|tree| tree.request.account_id == evidence.account_id
                    && tree.request.session_id == evidence.session_id
                    && tree.request.agent_no.unwrap_or(1) == key.agent_no()
                    && !tree.launch_id.is_nil()),
            "worker_exit_scope_mismatch"
        );
        Ok({
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::stops", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
            .bind(owner).execute(&mut *tx)).await?;
            anyhow::ensure!(locked.rows_affected() == 1, "account_unavailable");
            let agent_old: Option<String> = sql::query_scalar("SELECT value FROM provider_account_agent_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3 AND agent_no=$4")
            .bind(owner).bind(operation).bind(&evidence.session_id).bind(agent_no).fetch_optional(&mut *tx).await?;
            let agent_old: Option<Evidence> = agent_old
                .map(|value| -> Result<_> {
                    match serde_json::from_str::<super::agent_stops::AgentStop>(&value)? {
                        super::agent_stops::AgentStop::Current { evidence } => Ok(evidence),
                        super::agent_stops::AgentStop::Retired { .. } => {
                            anyhow::bail!("retired_agent_stop_forbidden")
                        }
                    }
                })
                .transpose()?;
            let legacy_old: Option<String> = sql::query_scalar("SELECT value FROM provider_account_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3")
            .bind(owner).bind(operation).bind(&evidence.session_id).fetch_optional(&mut *tx).await?;
            let legacy_old: Option<Evidence> = if agent_no == 1 {
                legacy_old
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?
            } else {
                None
            };
            let old = match (&agent_old, &legacy_old) {
                (Some(agent), Some(legacy)) => Some(strongest_evidence(agent, legacy)?),
                (Some(old), None) | (None, Some(old)) => Some(old.clone()),
                (None, None) => None,
            };
            let (evidence, historical) = if let Some(old) = old {
                let strongest = strongest_evidence(&old, evidence)?;
                // Existing durable proof may be replayed and mirrored without
                // requiring the historical transport to remain connected.
                let historical = strongest == old;
                (strongest, historical)
            } else {
                anyhow::ensure!(evidence.tree_exit.is_none(), "session_stop_unconfirmed");
                (evidence.clone(), false)
            };
            let value: String = sql::query_scalar("SELECT result FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
            .bind(owner).bind(operation).fetch_one(&mut *tx).await?;
            let receipt: Receipt = serde_json::from_str(&value)?;
            anyhow::ensure!(
                receipt.account_id == evidence.account_id
                    && receipt
                        .revocation
                        .as_ref()
                        .is_some_and(|plan| plan.sessions.iter().any(|target| target
                            .agent_nos
                            .contains(&u32::try_from(agent_no).unwrap_or(0))
                            && target.session_id == evidence.session_id
                            && target.machine_id.as_ref() == Some(&evidence.machine_id))),
                "stop_scope_mismatch"
            );
            if !historical {
                let value: String = sql::query_scalar(
                    "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
                )
                .bind(owner)
                .fetch_one(&mut *tx)
                .await?;
                let registry: Registry = serde_json::from_str(&value)?;
                anyhow::ensure!(
                    registry
                        .accounts
                        .iter()
                        .any(|account| account.id == evidence.account_id
                            && account.revoking
                            && !account.enabled),
                    "account_not_revoking"
                );
                let machine = sql::query("UPDATE machines SET encryption_public_key=encryption_public_key WHERE id=$1 AND \
            revoked_at_ms IS NULL")
            .bind(&evidence.machine_id).execute(&mut *tx).await?;
                anyhow::ensure!(machine.rows_affected() == 1, "machine_unavailable");
                let key: Option<String> =
                    sql::query_scalar("SELECT encryption_public_key FROM machines WHERE id=$1")
                        .bind(&evidence.machine_id)
                        .fetch_one(&mut *tx)
                        .await?;
                anyhow::ensure!(
                    key.is_some_and(|key| crate::digest::hex_sha256(key.as_bytes())
                        == evidence.recipient_fingerprint),
                    "machine_enrollment_changed"
                );
                anyhow::ensure!(connection_is_current(), "machine_connection_changed");
                let active: Option<i32> = sql::query_scalar("SELECT agent_no FROM session_agents WHERE session_id=$1 AND state='active' AND provider_account_id=$2").bind(&evidence.session_id).bind(evidence.account_id.as_str()).fetch_optional(&mut *tx).await?;
                let any_agent: bool = sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM session_agents WHERE session_id=$1)",
                )
                .bind(&evidence.session_id)
                .fetch_one(&mut *tx)
                .await?;
                let legacy_only = receipt.revocation.as_ref().is_some_and(|plan| {
                    plan.sessions.iter().any(|target| {
                        target.session_id == evidence.session_id && target.agent_nos == [1]
                    })
                });
                anyhow::ensure!(
                    active == Some(agent_no) || agent_no == 1 && !any_agent && legacy_only,
                    "stop_requires_current_agent_protocol_73"
                );
            }
            let value = serde_json::to_string(&super::agent_stops::AgentStop::Current {
                evidence: evidence.clone(),
            })?;
            sql::query("INSERT INTO provider_account_agent_stops(owner_user_id,operation_id,session_id,agent_no,value) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (owner_user_id,operation_id,session_id,agent_no) DO UPDATE SET value=excluded.value")
            .bind(owner).bind(operation).bind(&evidence.session_id).bind(agent_no).bind(value).execute(&mut *tx).await?;
            let target = receipt
                .revocation
                .as_ref()
                .and_then(|plan| {
                    plan.sessions
                        .iter()
                        .find(|target| target.session_id == evidence.session_id)
                })
                .ok_or_else(|| anyhow::anyhow!("stop_scope_mismatch"))?;
            let captured:Vec<i32>=sql::query_scalar("SELECT agent_no FROM provider_account_agent_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3")
            .bind(owner).bind(operation).bind(&evidence.session_id).fetch_all(&mut *tx).await?;
            if target
                .agent_nos
                .iter()
                .all(|number| i32::try_from(*number).is_ok_and(|number| captured.contains(&number)))
            {
                sql::query("INSERT INTO provider_account_stops (owner_user_id,operation_id,session_id,value) VALUES ($1,$2,$3,$4) ON CONFLICT (owner_user_id,operation_id,session_id) DO UPDATE SET value=excluded.value")
                .bind(owner).bind(operation).bind(&evidence.session_id).bind(serde_json::to_string(&evidence)?).execute(&mut *tx).await?;
            }
            sql::commit(tx).await?;
            evidence.clone()
        })
    }
}

#[cfg(test)]
mod tree_tests {
    use super::*;

    #[test]
    fn cleanup_requires_scoped_tree_exit_not_leader_ack() {
        let account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let mut evidence = Evidence {
            account_id,
            session_id: "session".into(),
            machine_id: "machine".into(),
            recipient_fingerprint: "key".into(),
            tree_exit: None,
        };
        assert_eq!(
            evidence.require_tree_exit().unwrap_err().to_string(),
            "session_tree_exit_unconfirmed"
        );
        let tree = crate::provider_account::WorkerExitObservation {
            request: crate::provider_account::WorkerExitRequest {
                agent_no: None,
                stop_command_id: None,
                account_id: evidence.account_id.clone(),
                session_id: evidence.session_id.clone(),
            },
            launch_id: uuid::Uuid::new_v4(),
        };
        evidence.tree_exit = Some(tree.clone());
        evidence.require_tree_exit().unwrap();
        for kind in ["session", "account", "launch"] {
            let mut wrong = tree.clone();
            match kind {
                "session" => wrong.request.session_id = "other".into(),
                "account" => {
                    wrong.request.account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
                }
                _ => wrong.launch_id = uuid::Uuid::nil(),
            }
            evidence.tree_exit = Some(wrong);
            assert_eq!(
                evidence.require_tree_exit().unwrap_err().to_string(),
                "session_tree_exit_scope_mismatch"
            );
        }
    }
}
