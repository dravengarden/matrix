//! Commit local cleanup completion without clearing the account admission fence.
use super::{grant_admission, grants, logins, readiness};
use crate::store::observed_sql as sql;
use crate::store::{
    Store,
    ledger_place::Stay,
    provider_accounts::{Receipt, Registry},
    tasks::{TaskTables, commands},
    workflows::ledger::{self as rows, WorkflowTables},
};
use anyhow::{Result, ensure};

impl Store {
    /// No remote effects. Evidence and completion are serialized with every
    /// account/login/grant writer. An unknown commit outcome is safe to retry
    /// with the original owner and operation; no cleanup is dispatched here.
    #[allow(clippy::too_many_lines)]
    pub async fn complete_provider_revocation(&self, owner: &str, operation: &str) -> Result<bool> {
        // The old rows of what has moved do not end any more. In the order of the move.
        let tasks = self.stay::<TaskTables>().await?;
        let workflows = self.stay::<WorkflowTables>().await?;
        let (tasks_here, workflows_here) = (tasks.home().is_none(), workflows.home().is_none());
        Ok({
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::completion", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
            .bind(owner).execute(&mut *tx)).await?;
            ensure!(locked.rows_affected() == 1, "account_unavailable");
            let value: String = sql::query_scalar("SELECT result FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
            .bind(owner).bind(operation).fetch_one(&mut *tx).await?;
            let mut receipt: Receipt = serde_json::from_str(&value)?;
            let plan = receipt
                .revocation
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("revocation_plan_missing"))?;
            ensure!(!receipt.account_id.is_default(), "named_account_required");
            // Exact historical completion never reacquires dispatch authority.
            if receipt.revocation_completed {
                return Ok(true);
            }
            let value: String = sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
            let registry: Registry = serde_json::from_str(&value)?;
            ensure!(
                registry
                    .accounts
                    .iter()
                    .any(|account| account.id == receipt.account_id
                        && account.revoking
                        && !account.enabled),
                "account_not_revoking"
            );
            if !super::agent_stops::all_satisfied_sqlite(&mut tx, owner, operation, &receipt, plan)
                .await?
            {
                return Ok(false);
            }
            for target in &plan.logins {
                let value: String = sql::query_scalar("SELECT value FROM provider_login_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(&target.operation_id).fetch_one(&mut *tx).await?;
                let login: logins::Receipt = serde_json::from_str(&value)?;
                if grant_admission::validate_login_cleanup(&receipt, target, &login, operation)
                    .is_err()
                {
                    return Ok(false);
                }
            }
            for target in &plan.grants {
                let value: String = sql::query_scalar("SELECT value FROM provider_account_grants WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(&target.operation_id).fetch_one(&mut *tx).await?;
                let grant: grants::Receipt = serde_json::from_str(&value)?;
                ensure!(
                    grant.account_id == receipt.account_id
                        && grant.machine_id == target.machine_id
                        && grant.operation_id == target.operation_id,
                    "grant_scope_mismatch"
                );
                if !readiness::grant_missing(&receipt, &grant).is_empty() {
                    return Ok(false);
                }
            }
            for target in &plan.browsers {
                if !receipt.browser_revocations.contains_key(&target.machine_id) {
                    return Ok(false);
                }
            }
            // A named-only account's sandbox (home and system user) is removed on every Machine.
            if !super::account_removals::missing(&receipt).is_empty() {
                return Ok(false);
            }
            if !super::super::portable::missing(&receipt).is_empty() {
                return Ok(false);
            }
            // A revoking account starts nothing new, so an answer of the ledger holds.
            if self
                .moved_work_of(receipt.account_id.as_str(), &tasks, &workflows)
                .await?
            {
                return Ok(false);
            }
            // Refuse completion while any Target Machine background command or
            // durable subagent for this account is still active or lacks confirmed cleanup.
            let active_bg: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM background_commands \
                 WHERE $2 AND provider_account_id = $1 \
                   AND (state IN ('starting', 'running', 'stopping') OR cleanup_state <> 'confirmed')",
        )
        .bind(receipt.account_id.as_str())
        .bind(tasks_here)
        .fetch_one(&mut *tx)
        .await?;
            if active_bg > 0 {
                return Ok(false);
            }
            let active_subagents: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM subagent_sessions \
                 WHERE provider_account_id = $1 \
                   AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
            )
            .bind(receipt.account_id.as_str())
            .fetch_one(&mut *tx)
            .await?;
            if active_subagents > 0 {
                return Ok(false);
            }
            let active_swarm_members =
                active_swarm_members(&mut tx, receipt.account_id.as_str()).await?;
            if active_swarm_members > 0 {
                return Ok(false);
            }
            let active_workflows: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM workflows \
                 WHERE $2 AND provider_account_id = $1 \
                   AND (state IN ('starting', 'running', 'cancelling') OR cleanup_state <> 'confirmed')",
        )
        .bind(receipt.account_id.as_str())
        .bind(workflows_here)
        .fetch_one(&mut *tx)
        .await?;
            if active_workflows > 0 {
                return Ok(false);
            }
            let active_workflow_agents: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM workflow_agents \
                 WHERE $2 AND provider_account_id = $1 \
                   AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
            )
            .bind(receipt.account_id.as_str())
            .bind(workflows_here)
            .fetch_one(&mut *tx)
            .await?;
            if active_workflow_agents > 0 {
                return Ok(false);
            }
            receipt.revocation_completed = true;
            sql::query("UPDATE provider_account_operations SET result=$3 WHERE owner_user_id=$1 AND operation_id=$2")
            .bind(owner).bind(operation).bind(serde_json::to_string(&receipt)?).execute(&mut *tx).await?;
            sql::commit(tx).await?;
            true
        })
    }

    /// Whether the ledger has a command, a workflow or an agent of this account that
    /// is not over, or not cleaned up.
    async fn moved_work_of(
        &self,
        account: &str,
        tasks: &Stay<'_>,
        workflows: &Stay<'_>,
    ) -> Result<bool> {
        if let Some(home) = tasks.home() {
            let account = account.to_owned();
            let read = move |db: &_| commands::held(db, commands::Of::Account(&account));
            if !home.read::<TaskTables, _>(read).await?.is_empty() {
                return Ok(true);
            }
        }
        let Some(home) = workflows.home() else {
            return Ok(false);
        };
        let account = account.to_owned();
        home.read::<WorkflowTables, _>(move |db| rows::holds_account(db, &account))
            .await
    }
}

async fn active_swarm_members(tx: &mut sqlx::SqliteConnection, account: &str) -> Result<i64> {
    Ok(sql::query_scalar(
        "SELECT COUNT(*) FROM swarm_members \
                 WHERE provider_account_id = $1 \
                   AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
    )
    .bind(account)
    .fetch_one(&mut *tx)
    .await?)
}
