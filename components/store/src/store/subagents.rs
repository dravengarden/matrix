//! Durable persistence for Controller-owned Tier B Antigravity subagents
//! (`subagent_definitions`, `subagent_sessions`, `subagent_turns`, `subagent_notices`).

mod cancel;
mod queries;
pub use cancel::{SubagentStopTarget, cancel_command_id};
#[cfg(test)]
mod tests;
pub mod types;

use crate::store::observed_sql as sql;
use anyhow::Result;

use super::{StorageBackend, Store, ledger_place::main};
pub use types::{
    AdmitSubagentStart, AdmitSubagentStartOutcome, AdmitSubagentTurn, AdmitSubagentTurnOutcome,
    DESCRIPTION_MAX_BYTES, ERROR_MAX_BYTES, MAX_ACTIVE_TIER_B_PER_MACHINE,
    MAX_ACTIVE_TIER_B_PER_PARENT, MAX_DEFINED_TYPES_PER_PARENT, MAX_TOTAL_TIER_B_PER_MACHINE,
    MAX_TOTAL_TIER_B_PER_PARENT, NOTICE_TEXT_MAX_BYTES, PROMPT_PREVIEW_MAX_BYTES, REPORT_MAX_BYTES,
    ROLE_MAX_BYTES, SYSTEM_PROMPT_MAX_BYTES, SettleSubagentTurn, SubagentCleanupState,
    SubagentDefinitionRecord, SubagentNoticeRecord, SubagentSessionRecord, SubagentState,
    SubagentTurnRecord, SubagentTurnState, SubagentWorkspaceMode, UpsertSubagentDefinition,
    UpsertSubagentDefinitionOutcome, completion_id_for_subagent_turn,
};

/// Managed subagents share the calls generation. There is no representation
/// for legacy rows in WORK, so even a finished turn prevents the move.
pub(in crate::store) const MANAGED_TABLES: [&str; 4] = [
    "subagent_definitions",
    "subagent_sessions",
    "subagent_turns",
    "subagent_notices",
];

pub(in crate::store) async fn require_empty(pool: &sqlx::SqlitePool) -> Result<()> {
    for table in MANAGED_TABLES {
        let query = format!("SELECT EXISTS(SELECT 1 FROM {table})");
        let any: bool = sql::query_scalar(&query).fetch_one(pool).await?;
        anyhow::ensure!(!any, "cannot move work while {table} has rows");
    }
    Ok(())
}

/// Fast DB-only Clear under `order_session_clear` (PostgreSQL):
/// - Withdraws enqueued `subagent_notices` (`consumed`, `session_cleared`) and
///   marks `accepted` notices `unknown` (`transcript_cleared`).
/// - Deletes `subagent_definitions` owned by `parent_session_id`.
/// - Transitions all non-killed `subagent_sessions` for `parent_session_id` to
///   `stopping` so the async reconciler stops keepers & soft-deletes children.
pub(in crate::store) async fn clear_on_transcript_clear_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE subagent_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'enqueued'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE subagent_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query("DELETE FROM subagent_definitions WHERE parent_session_id = $1")
        .bind(session_id)
        .execute(&mut **tx)
        .await?;
    sql::query(
        "UPDATE subagent_sessions \
         SET state = 'stopping', updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 \
           AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Fast DB-only Clear under `order_session_clear` (SQLite).
pub(in crate::store) async fn clear_on_transcript_clear_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE subagent_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'enqueued'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE subagent_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query("DELETE FROM subagent_definitions WHERE parent_session_id = ?1")
        .bind(session_id)
        .execute(&mut **tx)
        .await?;
    sql::query(
        "UPDATE subagent_sessions \
         SET state = 'stopping', updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 \
           AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

impl Store {
    /// Whether this session is a subagent. Swarm workers are subagents.
    pub async fn session_is_subagent(&self, session_id: &str) -> Result<bool> {
        Ok(super::eval_sources::read_source!(
            self,
            |pool, _postgres| {
                sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM subagent_sessions WHERE child_session_id = $1)",
                )
                .bind(session_id)
                .fetch_one(pool)
                .await
            }
        )?)
    }

    pub async fn upsert_subagent_definition(
        &self,
        req: UpsertSubagentDefinition,
    ) -> Result<UpsertSubagentDefinitionOutcome> {
        dispatch!(self, upsert_subagent_definition(req))
    }

    pub async fn get_subagent_definition(
        &self,
        parent_session_id: &str,
        name: &str,
    ) -> Result<Option<SubagentDefinitionRecord>> {
        dispatch!(self, get_subagent_definition(parent_session_id, name))
    }

    pub async fn list_subagent_definitions(
        &self,
        parent_session_id: &str,
    ) -> Result<Vec<SubagentDefinitionRecord>> {
        dispatch!(self, list_subagent_definitions(parent_session_id))
    }

    pub async fn admit_subagent_start(
        &self,
        req: AdmitSubagentStart,
    ) -> Result<AdmitSubagentStartOutcome> {
        let admission = self.admission().await?;
        let moved = admission.moved(&req.runtime_machine_id).await?;
        dispatch!(self, admit_subagent_start(req, moved))
    }

    pub async fn admit_subagent_turn(
        &self,
        req: AdmitSubagentTurn,
    ) -> Result<AdmitSubagentTurnOutcome> {
        let admission = self.admission().await?;
        // A subagent stays on its Machine.
        let machine: Option<String> = main!(
            self,
            db,
            sql::query_scalar(
                "SELECT runtime_machine_id FROM subagent_sessions \
                 WHERE parent_session_id = $1 AND subagent_id = $2"
            )
            .bind(&req.parent_session_id)
            .bind(&req.subagent_id)
            .fetch_optional(&db.pool)
            .await?
        );
        let moved = match machine {
            Some(machine) => admission.moved(&machine).await?,
            None => None,
        };
        dispatch!(self, admit_subagent_turn(req, moved))
    }

    pub async fn mark_subagent_running(
        &self,
        subagent_id: &str,
        expected_turn_seq: i64,
        workspace_path: Option<&str>,
        branch_name: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(
            self,
            mark_subagent_running(
                subagent_id,
                expected_turn_seq,
                workspace_path,
                branch_name,
                now_ms
            )
        )
    }

    pub async fn settle_subagent_turn(
        &self,
        req: SettleSubagentTurn,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(self, settle_subagent_turn(req))
    }

    pub async fn mark_subagent_stopping(
        &self,
        parent_session_id: &str,
        subagent_id: &str,
        now_ms: i64,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(
            self,
            mark_subagent_stopping(parent_session_id, subagent_id, now_ms)
        )
    }

    pub async fn mark_all_subagents_stopping_for_parent(
        &self,
        parent_session_id: &str,
        now_ms: i64,
    ) -> Result<Vec<SubagentSessionRecord>> {
        dispatch!(
            self,
            mark_all_subagents_stopping_for_parent(parent_session_id, now_ms)
        )
    }

    pub async fn confirm_subagent_killed(
        &self,
        subagent_id: &str,
        now_ms: i64,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(self, confirm_subagent_killed(subagent_id, now_ms))
    }

    pub async fn mark_subagent_failed_confirmed(
        &self,
        subagent_id: &str,
        error: &str,
        now_ms: i64,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(
            self,
            mark_subagent_failed_confirmed(subagent_id, error, now_ms)
        )
    }

    pub async fn subagent_session(
        &self,
        parent_session_id: &str,
        subagent_id: &str,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(self, subagent_session(parent_session_id, subagent_id))
    }

    pub async fn subagent_session_by_id(
        &self,
        subagent_id: &str,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(self, subagent_session_by_id(subagent_id))
    }

    pub async fn subagent_session_by_child(
        &self,
        child_session_id: &str,
    ) -> Result<Option<SubagentSessionRecord>> {
        dispatch!(self, subagent_session_by_child(child_session_id))
    }

    pub async fn list_subagent_sessions(
        &self,
        parent_session_id: &str,
    ) -> Result<Vec<SubagentSessionRecord>> {
        dispatch!(self, list_subagent_sessions(parent_session_id))
    }

    pub async fn subagent_turn(&self, id: &str, seq: i64) -> Result<Option<SubagentTurnRecord>> {
        dispatch!(self, subagent_turn(id, seq))
    }

    pub async fn list_subagent_turns(&self, subagent_id: &str) -> Result<Vec<SubagentTurnRecord>> {
        dispatch!(self, list_subagent_turns(subagent_id))
    }

    pub async fn subagent_notice(
        &self,
        parent_session_id: &str,
        completion_id: &str,
    ) -> Result<Option<SubagentNoticeRecord>> {
        dispatch!(self, subagent_notice(parent_session_id, completion_id))
    }

    pub async fn withdraw_subagent_notices_up_to(
        &self,
        parent_session_id: &str,
        subagent_id: &str,
        max_turn_seq: i64,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        dispatch!(
            self,
            withdraw_subagent_notices_up_to(
                parent_session_id,
                subagent_id,
                max_turn_seq,
                reason,
                now_ms
            )
        )
    }

    pub async fn unsettled_subagent_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<SubagentNoticeRecord>> {
        dispatch!(
            self,
            unsettled_subagent_notices_page(after, limit.clamp(1, 200))
        )
    }

    pub async fn non_terminal_or_unconfirmed_subagents(
        &self,
    ) -> Result<Vec<SubagentSessionRecord>> {
        dispatch!(self, non_terminal_or_unconfirmed_subagents())
    }

    pub async fn active_or_unconfirmed_subagents_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<SubagentSessionRecord>> {
        dispatch!(
            self,
            active_or_unconfirmed_subagents_for_account(account_id)
        )
    }
}
