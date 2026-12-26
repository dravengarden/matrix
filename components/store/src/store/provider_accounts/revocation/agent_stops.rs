//! Agent-scoped revocation evidence. The legacy receipt remains available
//! for protocol-72 agent 1; recorded retired proof never dispatches a stop.
use super::{SessionTarget, stops::Evidence};
use crate::session_agent_key::SessionAgentKey;
use crate::store::{
    Store, observed_sql as sql,
    provider_accounts::Receipt,
    session_marks::agents::{KNOWN, Moved},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentStop {
    Retired { exit: serde_json::Value },
    Current { evidence: Evidence },
}

impl AgentStop {
    pub fn retired(&self) -> bool {
        matches!(self, Self::Retired { exit } if exit["tree_exited"]==true && exit["stops_settled"]==true && exit["admission_released"]==true)
    }
}

/// Agent 1's predecessor may strengthen its legacy stop while R1 is rolled
/// back. Prefer that tree proof only for the exact matching current evidence.
#[must_use]
pub fn current_evidence<'a>(current: &'a Evidence, legacy: Option<&'a Evidence>) -> &'a Evidence {
    legacy
        .filter(|old| {
            current.tree_exit.is_none()
                && old.require_tree_exit().is_ok()
                && old.account_id == current.account_id
                && old.session_id == current.session_id
                && old.machine_id == current.machine_id
                && old.recipient_fingerprint == current.recipient_fingerprint
        })
        .unwrap_or(current)
}

pub(in crate::store) async fn capture_retired_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner: &str,
    operation: &str,
    receipt: &Receipt,
    moved: &Moved,
) -> Result<()> {
    let Some(plan) = &receipt.revocation else {
        return Ok(());
    };
    let mut rows: Vec<(String,i64,Option<serde_json::Value>)>=sql::query_as("SELECT a.session_id,a.agent_no,a.exit_evidence FROM session_agents a JOIN sessions s ON s.id=a.session_id WHERE COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END)=$1 AND a.provider_account_id=$2 AND a.state='retired' AND typeof(a.agent_no)='integer'")
                .bind(owner).bind(receipt.account_id.as_str()).fetch_all(&mut **tx).await?;
    rows.retain(|(session, ..)| moved.is_here(session));
    let there = moved.of_account(receipt.account_id.as_str());
    for (session, _, agent) in there.filter(|(.., agent)| !agent.active) {
        rows.push((session.clone(), agent.agent_no, agent.exit.clone()));
    }
    rows.retain(|(_, number, _)| super::valid_number(*number));
    for (session, number, exit) in rows {
        if !plan.sessions.iter().any(|target| {
            target.session_id == session
                && u32::try_from(number).is_ok_and(|n| target.agent_nos.contains(&n))
        }) {
            continue;
        }
        if let Some(exit) = exit {
            let value = AgentStop::Retired { exit };
            if value.retired() {
                sql::query("INSERT INTO provider_account_agent_stops(owner_user_id,operation_id,session_id,agent_no,value) VALUES ($1,$2,$3,$4,$5) ON CONFLICT(owner_user_id,operation_id,session_id,agent_no) DO UPDATE SET value=excluded.value")
                            .bind(owner).bind(operation).bind(session).bind(number).bind(serde_json::to_string(&value)?).execute(&mut **tx).await?;
            }
        }
    }
    // Retired-only targets are complete as soon as the captured proof
    // is durable. No synthetic Machine observation is fabricated.
    for target in &plan.sessions {
        let count: i64=sql::query_scalar("SELECT COUNT(*) FROM provider_account_agent_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3")
                    .bind(owner).bind(operation).bind(&target.session_id).fetch_one(&mut **tx).await?;
        if usize::try_from(count)? == target.agent_nos.len()
            && let Some(machine) = &target.machine_id
        {
            let aggregate = Evidence {
                account_id: receipt.account_id.clone(),
                session_id: target.session_id.clone(),
                machine_id: machine.clone(),
                recipient_fingerprint: String::new(),
                tree_exit: None,
            };
            sql::query("INSERT INTO provider_account_stops(owner_user_id,operation_id,session_id,value) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                        .bind(owner).bind(operation).bind(&target.session_id).bind(serde_json::to_string(&aggregate)?).execute(&mut **tx).await?;
        }
    }
    Ok(())
}

impl Store {
    /// The number and the account of the active agent, and whether the session has any
    /// agent.
    pub(super) async fn current_agent(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        session: &str,
    ) -> Result<(Option<(i32, Option<String>)>, bool)> {
        let known = format!("{KNOWN} WHERE s.id=$1");
        let known = sql::query_as(&known).bind(session);
        let moved = self.moved_agents(known.fetch_all(&mut **tx).await?).await;
        anyhow::ensure!(moved.unknown.is_empty(), "session_agents_unknown");
        if let Some(agents) = moved.agents(session) {
            let active = agents.iter().find(|agent| agent.active);
            let active = active
                .map(|agent| anyhow::Ok((i32::try_from(agent.agent_no)?, agent.account.clone())));
            return Ok((active.transpose()?, true));
        }
        let active = "SELECT agent_no,provider_account_id FROM session_agents WHERE session_id=$1 AND state='active'";
        let active = sql::query_as(active).bind(session);
        let any = "SELECT EXISTS(SELECT 1 FROM session_agents WHERE session_id=$1)";
        let any = sql::query_scalar(any).bind(session);
        Ok((
            active.fetch_optional(&mut **tx).await?,
            any.fetch_one(&mut **tx).await?,
        ))
    }

    pub async fn provider_account_agent_stop(
        &self,
        owner: &str,
        operation: &str,
        key: &SessionAgentKey,
    ) -> Result<Option<AgentStop>> {
        let query = "SELECT value FROM provider_account_agent_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3 AND agent_no=$4";
        let number = i32::try_from(key.agent_no())?;
        let value: Option<String> = sql::query_scalar(query)
            .bind(owner)
            .bind(operation)
            .bind(key.session_id())
            .bind(number)
            .fetch_optional(&self.sqlite().pool)
            .await?;
        Ok(value
            .map(|value| serde_json::from_str(&value))
            .transpose()?)
    }
    pub async fn current_revocation_agent_key(
        &self,
        target: &SessionTarget,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<SessionAgentKey> {
        let mut tx = sql::begin(&self.sqlite().pool).await?;
        let (active, _) = self.current_agent(&mut tx, &target.session_id).await?;
        sql::commit(tx).await?;
        let number = if let Some((number, current_account)) = active {
            anyhow::ensure!(
                current_account.as_deref() == Some(account.as_str()),
                "stop_requires_current_agent"
            );
            u32::try_from(number)?
        } else {
            anyhow::ensure!(target.agent_nos == [1], "stop_requires_current_agent");
            1
        };
        anyhow::ensure!(
            number > 0 && target.agent_nos.contains(&number),
            "stop_scope_mismatch"
        );
        Ok(SessionAgentKey::new(&target.session_id, number))
    }

    pub async fn revocation_target_retired(
        &self,
        owner: &str,
        operation: &str,
        target: &SessionTarget,
    ) -> Result<bool> {
        anyhow::ensure!(
            !target.agent_nos.is_empty() && target.agent_nos.iter().all(|n| *n > 0),
            "invalid revocation agent scope"
        );
        for number in &target.agent_nos {
            if !self
                .provider_account_agent_stop(
                    owner,
                    operation,
                    &SessionAgentKey::new(&target.session_id, *number),
                )
                .await?
                .is_some_and(|e| e.retired())
            {
                return Ok(false);
            }
        }
        Ok(!target.agent_nos.is_empty())
    }
}

pub(in crate::store::provider_accounts) async fn all_satisfied_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner: &str,
    operation: &str,
    receipt: &Receipt,
    plan: &super::Plan,
) -> Result<bool> {
    if plan.has_unknown_agents() {
        return Ok(false);
    }
    for target in &plan.sessions {
        anyhow::ensure!(
            !target.agent_nos.is_empty() && target.agent_nos.iter().all(|n| *n > 0),
            "invalid revocation agent scope"
        );
        let value: Option<String> = sql::query_scalar("SELECT value FROM provider_account_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3")
                    .bind(owner).bind(operation).bind(&target.session_id).fetch_optional(&mut **tx).await?;
        let stopped: Option<Evidence> = value
            .map(|value| serde_json::from_str(&value))
            .transpose()?;
        for agent in &target.agent_nos {
            let value:Option<String>=sql::query_scalar("SELECT value FROM provider_account_agent_stops WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3 AND agent_no=$4").bind(owner).bind(operation).bind(&target.session_id).bind(i32::try_from(*agent)?).fetch_optional(&mut **tx).await?;
            let evidence: Option<AgentStop> = value
                .map(|value| serde_json::from_str(&value))
                .transpose()?;
            let missing = match evidence {
                Some(e) if e.retired() => vec![],
                Some(AgentStop::Current { evidence }) => super::readiness::session_missing(
                    receipt,
                    target,
                    Some(current_evidence(
                        &evidence,
                        if *agent == 1 { stopped.as_ref() } else { None },
                    )),
                ),
                Some(AgentStop::Retired { .. }) => return Ok(false),
                None => super::readiness::session_missing(
                    receipt,
                    target,
                    if *agent == 1 { stopped.as_ref() } else { None },
                ),
            };
            if !missing.is_empty() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

// A historical plan may outlive all session rows. Seed its exact durable
// receipts to exercise cleanup admission without a Machine or real logout.
#[cfg(any(test, feature = "test-support"))]
pub(in crate::store::provider_accounts) async fn seed_stop_fixture(
    store: &Store,
    owner: &str,
    operation: &str,
    current: bool,
) -> (Evidence, Evidence) {
    let mut receipt = store
        .provider_account_receipt(owner, operation)
        .await
        .unwrap()
        .unwrap();
    let weak = Evidence {
        account_id: receipt.account_id.clone(),
        session_id: "historical-agent".into(),
        machine_id: "hawk".into(),
        recipient_fingerprint: if current {
            "fingerprint".into()
        } else {
            String::new()
        },
        tree_exit: None,
    };
    let mut strong = weak.clone();
    strong.tree_exit = Some(crate::provider_account::WorkerExitObservation {
        request: crate::provider_account::WorkerExitRequest {
            agent_no: None,
            account_id: weak.account_id.clone(),
            session_id: weak.session_id.clone(),
            stop_command_id: None,
        },
        launch_id: uuid::Uuid::new_v4(),
    });
    receipt
        .revocation
        .as_mut()
        .unwrap()
        .sessions
        .push(SessionTarget {
            session_id: weak.session_id.clone(),
            machine_id: Some(weak.machine_id.clone()),
            agent_nos: vec![1],
        });
    let agent = if current {
        AgentStop::Current {
            evidence: weak.clone(),
        }
    } else {
        AgentStop::Retired {
            exit: serde_json::json!({"tree_exited":true,"stops_settled":true,"admission_released":true}),
        }
    };
    let legacy = if current { &strong } else { &weak };
    sql::query("UPDATE provider_account_operations SET result=$3 WHERE owner_user_id=$1 AND operation_id=$2").bind(owner).bind(operation).bind(serde_json::to_string(&receipt).unwrap()).execute(&store.sqlite().pool).await.unwrap();
    sql::query("INSERT INTO provider_account_stops(owner_user_id,operation_id,session_id,value) VALUES ($1,$2,$3,$4)").bind(owner).bind(operation).bind(&weak.session_id).bind(serde_json::to_string(legacy).unwrap()).execute(&store.sqlite().pool).await.unwrap();
    sql::query("INSERT INTO provider_account_agent_stops(owner_user_id,operation_id,session_id,agent_no,value) VALUES ($1,$2,$3,1,$4)").bind(owner).bind(operation).bind(&weak.session_id).bind(serde_json::to_string(&agent).unwrap()).execute(&store.sqlite().pool).await.unwrap();
    (weak, strong)
}
