//! Shared unified runtime-Machine capacity accounting and global lock order
//! across Stage 2 durable Tier B subagents (`subagent_sessions`) and Stage 3
//! Cowboy-hosted Swarm workers (`swarm_members`).
//!
//! Global PostgreSQL lock order for EVERY admission transaction in both
//! `subagents/queries.rs` and `swarms/queries.rs`:
//! 1. `lock_runtime_machine_cap_tx` (`pg_advisory_xact_lock` on PG; `BEGIN IMMEDIATE` on SQLite)
//! 2. `check_account_active_tx` (`provider_account_registries` row lock + control state check)
//! 3. Parent/Swarm/Member row locks (`sessions` / `swarms` / `swarm_members` `FOR UPDATE`)
//! 4. Unified cap counts (`check_machine_child_caps_tx`) and state mutation.
//!
//! Once the workflows are in the Home ledger, no transaction covers all children.
//! Then `Admission` comes first, for the admissions in both places, and is held
//! until the commit.

use super::{
    StorageBackend, Store,
    ledger_place::{Stay, main},
    observed_sql as sql,
    workflows::{
        ledger::{WorkflowTables, load},
        rules::Load,
    },
};
use anyhow::{Context as _, Result};
use tokio::sync::MutexGuard;

use crate::account_controls::AccountState;
use crate::store::provider_accounts::Registry;

/// Maximum active durable children (`subagent_sessions` starting/running +
/// `swarm_members` starting/working) per runtime Machine.
pub const MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE: i64 = 8;

/// Maximum unconfirmed/non-terminal durable children (`subagent_sessions` +
/// `swarm_members` where `NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')`)
/// per runtime Machine.
pub const MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE: i64 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineChildCapRejection {
    ActiveLimit,
    TotalLimit,
}

/// Acquire the per-`runtime_machine_id` advisory transaction lock on PostgreSQL
/// (step 1 of the global admission lock order). Must be called BEFORE locking
/// `provider_account_registries`, `sessions`, `swarms`, or `swarm_members`.
pub async fn lock_runtime_machine_cap_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    runtime_machine_id: &str,
) -> Result<()> {
    sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("cowboy_machine_child_cap:{runtime_machine_id}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Acquire the per-`target_machine_id` advisory transaction lock on PostgreSQL
/// for `workflows.start` admission (step 1 of the total lock order; never nested
/// with `lock_runtime_machine_cap_pg` and never taken by Clear/Trash/Revocation/Stop).
pub async fn lock_target_workflow_cap_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    target_machine_id: &str,
) -> Result<()> {
    sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("cowboy_target_workflow_cap:{target_machine_id}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// No-op on SQLite (`BEGIN IMMEDIATE` already serializes write transactions).
pub async fn lock_target_workflow_cap_sqlite(
    _tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    _target_machine_id: &str,
) -> Result<()> {
    Ok(())
}

/// Returns `true` if ANY durable child across `subagent_sessions`, `swarm_members`,
/// or `workflow_agents` on `runtime_machine_id` is currently making progress
/// (`starting`, `running`/`working`, or `stopping` with `cleanup_state <> 'confirmed'`).
pub async fn has_progressing_children_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    runtime_machine_id: &str,
) -> Result<bool> {
    let progressing: bool = sql::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM subagent_sessions \
             WHERE runtime_machine_id = $1 \
               AND (state IN ('starting', 'running') \
                    OR (state = 'stopping' AND cleanup_state <> 'confirmed')) \
         ) OR EXISTS ( \
             SELECT 1 FROM swarm_members \
             WHERE runtime_machine_id = $1 \
               AND (state IN ('starting', 'working') \
                    OR (state = 'stopping' AND cleanup_state <> 'confirmed')) \
         ) OR EXISTS ( \
             SELECT 1 FROM workflow_agents \
             WHERE runtime_machine_id = $1 \
               AND (state IN ('starting', 'running') \
                    OR (state = 'stopping' AND cleanup_state <> 'confirmed')) \
         )",
    )
    .bind(runtime_machine_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(progressing)
}

/// SQLite counterpart to [`has_progressing_children_pg`].
pub async fn has_progressing_children_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    runtime_machine_id: &str,
) -> Result<bool> {
    let progressing: i64 = sql::query_scalar(
        "SELECT ( \
             EXISTS ( \
                 SELECT 1 FROM subagent_sessions \
                 WHERE runtime_machine_id = ?1 \
                   AND (state IN ('starting', 'running') \
                        OR (state = 'stopping' AND cleanup_state <> 'confirmed')) \
             ) OR EXISTS ( \
                 SELECT 1 FROM swarm_members \
                 WHERE runtime_machine_id = ?1 \
                   AND (state IN ('starting', 'working') \
                        OR (state = 'stopping' AND cleanup_state <> 'confirmed')) \
             ) OR EXISTS ( \
                 SELECT 1 FROM workflow_agents \
                 WHERE runtime_machine_id = ?1 \
                   AND (state IN ('starting', 'running') \
                        OR (state = 'stopping' AND cleanup_state <> 'confirmed')) \
             ) \
         )",
    )
    .bind(runtime_machine_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(progressing != 0)
}

/// No-op on SQLite (`BEGIN IMMEDIATE` already serializes write transactions).
pub async fn lock_runtime_machine_cap_sqlite(
    _tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    _runtime_machine_id: &str,
) -> Result<()> {
    Ok(())
}

/// Step 2 of the global lock order (PostgreSQL): lock `provider_account_registries`
/// and confirm `provider_account_id` is enabled, not revoking, and not stopped by
/// `provider_account_controls`.
pub async fn check_account_active_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    owner_user_id: &str,
    provider_account_id: &str,
) -> Result<bool> {
    if provider_account_id.is_empty() {
        return Ok(true);
    }
    let locked = sql::query(
        "UPDATE provider_account_registries SET revision = revision \
         WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .execute(&mut **tx)
    .await?;
    if locked.rows_affected() != 1 {
        return Ok(false);
    }
    let raw_registry: String =
        sql::query_scalar("SELECT value FROM provider_account_registries WHERE owner_user_id = $1")
            .bind(owner_user_id)
            .fetch_one(&mut **tx)
            .await?;
    let registry: Registry = serde_json::from_str(&raw_registry)?;
    let active = registry
        .accounts
        .iter()
        .any(|acc| acc.id.as_str() == provider_account_id && acc.enabled && !acc.revoking);
    if !active {
        return Ok(false);
    }
    let ctrl_state: Option<String> = sql::query_scalar(
        "SELECT state FROM provider_account_controls WHERE account_id = $1 FOR SHARE",
    )
    .bind(provider_account_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(raw_state) = ctrl_state
        && AccountState::parse(&raw_state).is_none_or(AccountState::stops_units)
    {
        return Ok(false);
    }
    Ok(true)
}

/// Step 2 of the global lock order (SQLite).
pub async fn check_account_active_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner_user_id: &str,
    provider_account_id: &str,
) -> Result<bool> {
    if provider_account_id.is_empty() {
        return Ok(true);
    }
    let locked = sql::query(
        "UPDATE provider_account_registries SET revision = revision \
         WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .execute(&mut **tx)
    .await?;
    if locked.rows_affected() != 1 {
        return Ok(false);
    }
    let raw_registry: String =
        sql::query_scalar("SELECT value FROM provider_account_registries WHERE owner_user_id = $1")
            .bind(owner_user_id)
            .fetch_one(&mut **tx)
            .await?;
    let registry: Registry = serde_json::from_str(&raw_registry)?;
    let active = registry
        .accounts
        .iter()
        .any(|acc| acc.id.as_str() == provider_account_id && acc.enabled && !acc.revoking);
    if !active {
        return Ok(false);
    }
    let ctrl_state: Option<String> =
        sql::query_scalar("SELECT state FROM provider_account_controls WHERE account_id = $1")
            .bind(provider_account_id)
            .fetch_optional(&mut **tx)
            .await?;
    if let Some(raw_state) = ctrl_state
        && AccountState::parse(&raw_state).is_none_or(AccountState::stops_units)
    {
        return Ok(false);
    }
    Ok(true)
}

/// Check unified active & total runtime-Machine child capacity across both
/// `subagent_sessions` and `swarm_members` (PostgreSQL). `moved`: the agents of
/// workflows, if they are in the Home ledger. Their old rows then say nothing.
pub async fn check_machine_child_caps_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    runtime_machine_id: &str,
    additional_active: i64,
    additional_total: i64,
    moved: Option<Load>,
) -> Result<Option<MachineChildCapRejection>> {
    if additional_active > 0 {
        let sub_active: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM subagent_sessions \
             WHERE runtime_machine_id = $1 AND state IN ('starting', 'running')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let swarm_active: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM swarm_members \
             WHERE runtime_machine_id = $1 AND state IN ('starting', 'working')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let wf_active: i64 = match moved {
            Some(agents) => agents.active,
            None => {
                sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
             WHERE runtime_machine_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(runtime_machine_id)
                .fetch_one(&mut **tx)
                .await?
            }
        };
        if sub_active + swarm_active + wf_active + additional_active
            > MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE
        {
            return Ok(Some(MachineChildCapRejection::ActiveLimit));
        }
    }
    if additional_total > 0 {
        let sub_total: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM subagent_sessions \
             WHERE runtime_machine_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let swarm_total: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM swarm_members \
             WHERE runtime_machine_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let wf_total: i64 = match moved {
            Some(agents) => agents.total,
            None => {
                sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
             WHERE runtime_machine_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
                )
                .bind(runtime_machine_id)
                .fetch_one(&mut **tx)
                .await?
            }
        };
        if sub_total + swarm_total + wf_total + additional_total
            > MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE
        {
            return Ok(Some(MachineChildCapRejection::TotalLimit));
        }
    }
    Ok(None)
}

/// Check unified active & total runtime-Machine child capacity across both
/// `subagent_sessions` and `swarm_members` (SQLite).
pub async fn check_machine_child_caps_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    runtime_machine_id: &str,
    additional_active: i64,
    additional_total: i64,
    moved: Option<Load>,
) -> Result<Option<MachineChildCapRejection>> {
    if additional_active > 0 {
        let sub_active: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM subagent_sessions \
             WHERE runtime_machine_id = $1 AND state IN ('starting', 'running')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let swarm_active: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM swarm_members \
             WHERE runtime_machine_id = $1 AND state IN ('starting', 'working')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let wf_active: i64 = match moved {
            Some(agents) => agents.active,
            None => {
                sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
             WHERE runtime_machine_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(runtime_machine_id)
                .fetch_one(&mut **tx)
                .await?
            }
        };
        if sub_active + swarm_active + wf_active + additional_active
            > MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE
        {
            return Ok(Some(MachineChildCapRejection::ActiveLimit));
        }
    }
    if additional_total > 0 {
        let sub_total: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM subagent_sessions \
             WHERE runtime_machine_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let swarm_total: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM swarm_members \
             WHERE runtime_machine_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
        )
        .bind(runtime_machine_id)
        .fetch_one(&mut **tx)
        .await?;
        let wf_total: i64 = match moved {
            Some(agents) => agents.total,
            None => {
                sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
             WHERE runtime_machine_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
                )
                .bind(runtime_machine_id)
                .fetch_one(&mut **tx)
                .await?
            }
        };
        if sub_total + swarm_total + wf_total + additional_total
            > MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE
        {
            return Ok(Some(MachineChildCapRejection::TotalLimit));
        }
    }
    Ok(None)
}

/// Nobody else can take room for a child while this is held.
pub(in crate::store) struct Admission<'a> {
    _one: MutexGuard<'a, ()>,
    /// Where the workflows are cannot change either.
    workflows: Stay<'a>,
}

impl<'a> Admission<'a> {
    pub(in crate::store) fn workflows(&self) -> &Stay<'a> {
        &self.workflows
    }

    /// The agents of workflows on the Machine, if they are in the ledger.
    pub(in crate::store) async fn moved(&self, machine: &str) -> Result<Option<Load>> {
        let Some(home) = self.workflows.home() else {
            return Ok(None);
        };
        let machine = machine.to_owned();
        let read = move |db: &_| load(db, &machine);
        home.read::<WorkflowTables, _>(read).await.map(Some)
    }
}

impl Store {
    /// Every admission of a child takes this first, before its transaction.
    ///
    /// # Errors
    /// When nobody can say where the workflows are.
    pub(in crate::store) async fn admission(&self) -> Result<Admission<'_>> {
        Ok(Admission {
            _one: self.moved.admissions.lock().await,
            workflows: self.stay::<WorkflowTables>().await?,
        })
    }

    /// The children on a Machine that are not agents of a workflow. They stay in
    /// the main Store. Only true while the `Admission` is held.
    pub(in crate::store) async fn other_children(
        &self,
        _held: &Admission<'_>,
        machine: &str,
    ) -> Result<Load> {
        const COUNT: &str = "SELECT \
            COUNT(CASE WHEN state IN ('starting', 'running', 'working') THEN 1 END), \
            COUNT(CASE WHEN NOT (state IN ('killed', 'failed') \
                AND cleanup_state = 'confirmed') THEN 1 END), \
            COUNT(CASE WHEN state IN ('starting', 'running', 'working') \
                OR (state = 'stopping' AND cleanup_state <> 'confirmed') THEN 1 END) \
            FROM (SELECT state, cleanup_state FROM subagent_sessions WHERE runtime_machine_id = $1 \
                UNION ALL \
                SELECT state, cleanup_state FROM swarm_members WHERE runtime_machine_id = $1) \
            AS children";
        let (active, total, progressing): (i64, i64, i64) = main!(
            self,
            db,
            sql::query_as(COUNT)
                .bind(machine)
                .fetch_one(&db.pool)
                .await
                .context("count the children on a Machine")?
        );
        Ok(Load {
            active,
            total,
            progressing: progressing > 0,
        })
    }
}
