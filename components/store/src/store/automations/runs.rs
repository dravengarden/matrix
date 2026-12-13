//! PostgreSQL and SQLite run queries for Cowboy Automations (`docs/automations.md` §5).

mod admission;
mod notifications;
mod settlement;

pub use settlement::MarkSeenOutcome;

use crate::store::observed_sql as sql;
use anyhow::Result;

use super::types::{
    AutomationMachineFenceRecord, AutomationRunRecord, RunState, StateDisposition, TriageRunItem,
    TriggerSource,
};
use crate::store::{PostgresStorage, SqliteStorage};

pub(super) const RUN_COLS: &str = "id, automation_id, revision_id, owner_user_id, trigger_source, \
    scheduled_slot_ms, due_at_ms, pause_epoch, provider_account_id, execution_machine_id, \
    runtime_machine_id, session_id, active_turn_id, worker_epoch, command_id, \
    provider_generation_digest, target_executor_digest, workspace_incarnation_id, state, \
    deferred_until_ms, defer_expires_at_ms, defer_attempts, defer_reason, base_state_version, \
    committed_state_version, state_disposition, preflight_json, outcome_json, \
    malformed_outcome_attempted, headline, summary_md, artifacts_json, unstructured, usage_json, \
    error_code, error_detail, stop_requested_at_ms, stop_reason, seen_at_ms, created_at_ms, \
    started_at_ms, finished_at_ms, updated_at_ms";

#[derive(sqlx::FromRow)]
pub(super) struct RunRow {
    id: String,
    automation_id: String,
    revision_id: String,
    owner_user_id: String,
    trigger_source: String,
    scheduled_slot_ms: Option<i64>,
    due_at_ms: Option<i64>,
    pause_epoch: i64,
    provider_account_id: String,
    execution_machine_id: String,
    runtime_machine_id: String,
    session_id: Option<String>,
    active_turn_id: Option<String>,
    worker_epoch: Option<String>,
    command_id: Option<String>,
    provider_generation_digest: Option<String>,
    target_executor_digest: Option<String>,
    workspace_incarnation_id: Option<String>,
    state: String,
    deferred_until_ms: Option<i64>,
    defer_expires_at_ms: Option<i64>,
    defer_attempts: i64,
    defer_reason: Option<String>,
    base_state_version: i64,
    committed_state_version: Option<i64>,
    state_disposition: Option<String>,
    preflight_json: Option<String>,
    outcome_json: Option<String>,
    malformed_outcome_attempted: bool,
    headline: Option<String>,
    summary_md: Option<String>,
    artifacts_json: Option<String>,
    unstructured: bool,
    usage_json: Option<String>,
    error_code: Option<String>,
    error_detail: Option<String>,
    stop_requested_at_ms: Option<i64>,
    stop_reason: Option<String>,
    seen_at_ms: Option<i64>,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    updated_at_ms: i64,
}

impl RunRow {
    pub(super) fn decode(self) -> Result<AutomationRunRecord> {
        Ok(AutomationRunRecord {
            id: self.id,
            automation_id: self.automation_id,
            revision_id: self.revision_id,
            owner_user_id: self.owner_user_id,
            trigger_source: TriggerSource::parse(&self.trigger_source)?,
            scheduled_slot_ms: self.scheduled_slot_ms,
            due_at_ms: self.due_at_ms,
            pause_epoch: self.pause_epoch,
            provider_account_id: self.provider_account_id,
            execution_machine_id: self.execution_machine_id,
            runtime_machine_id: self.runtime_machine_id,
            session_id: self.session_id,
            active_turn_id: self.active_turn_id,
            worker_epoch: self.worker_epoch,
            command_id: self.command_id,
            provider_generation_digest: self.provider_generation_digest,
            target_executor_digest: self.target_executor_digest,
            workspace_incarnation_id: self.workspace_incarnation_id,
            state: RunState::parse(&self.state)?,
            deferred_until_ms: self.deferred_until_ms,
            defer_expires_at_ms: self.defer_expires_at_ms,
            defer_attempts: self.defer_attempts,
            defer_reason: self.defer_reason,
            base_state_version: self.base_state_version,
            committed_state_version: self.committed_state_version,
            state_disposition: self
                .state_disposition
                .as_deref()
                .map(StateDisposition::parse)
                .transpose()?,
            preflight_json: self.preflight_json,
            outcome_json: self.outcome_json,
            malformed_outcome_attempted: self.malformed_outcome_attempted,
            headline: self.headline,
            summary_md: self.summary_md,
            artifacts_json: self.artifacts_json,
            unstructured: self.unstructured,
            usage_json: self.usage_json,
            error_code: self.error_code,
            error_detail: self.error_detail,
            stop_requested_at_ms: self.stop_requested_at_ms,
            stop_reason: self.stop_reason,
            seen_at_ms: self.seen_at_ms,
            created_at_ms: self.created_at_ms,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct TriageRow {
    #[sqlx(flatten)]
    run: RunRow,
    automation_slug: String,
    automation_title: String,
    automation_state: String,
}

#[derive(sqlx::FromRow)]
struct FenceRow {
    run_id: String,
    machine_id: String,
    fence_kind: String,
    state: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

macro_rules! automation_run_reads_impl {
    ($storage:ty, $max_fn:literal) => {
        impl $storage {
            pub(super) async fn list_automation_runs(
                &self,
                automation_id: &str,
                limit: i64,
            ) -> Result<Vec<AutomationRunRecord>> {
                let sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs \
                     WHERE automation_id = $1 ORDER BY created_at_ms DESC LIMIT $2"
                );
                let rows = sql::query_as::<_, RunRow>(&sql)
                    .bind(automation_id)
                    .bind(limit.clamp(1, 200))
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(RunRow::decode).collect()
            }

            pub(super) async fn get_automation_run(
                &self,
                run_id: &str,
            ) -> Result<Option<AutomationRunRecord>> {
                let sql = format!("SELECT {RUN_COLS} FROM automation_runs WHERE id = $1");
                let row = sql::query_as::<_, RunRow>(&sql)
                    .bind(run_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(RunRow::decode).transpose()
            }

            pub(super) async fn get_automation_run_by_session(
                &self,
                session_id: &str,
            ) -> Result<Option<AutomationRunRecord>> {
                let sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs \
                     WHERE session_id = $1 ORDER BY created_at_ms DESC LIMIT 1"
                );
                let row = sql::query_as::<_, RunRow>(&sql)
                    .bind(session_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(RunRow::decode).transpose()
            }

            pub(super) async fn list_automation_triage_runs(
                &self,
                owner_user_id: &str,
                unread_only: bool,
                limit: i64,
            ) -> Result<Vec<TriageRunItem>> {
                let cols = RUN_COLS
                    .split(", ")
                    .map(|c| format!("r.{c}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let seen_filter = if unread_only {
                    "AND r.seen_at_ms IS NULL"
                } else {
                    ""
                };
                let sql = format!(
                    "SELECT {cols}, a.slug AS automation_slug, a.title AS automation_title, \
                            a.state AS automation_state \
                     FROM automation_runs r \
                     JOIN automations a ON a.id = r.automation_id \
                     WHERE r.owner_user_id = $1 \
                       AND r.state IN ('completed', 'needs_attention', 'failed') \
                       {seen_filter} \
                     ORDER BY COALESCE(r.finished_at_ms, r.created_at_ms) DESC LIMIT $2"
                );
                let rows = sql::query_as::<_, TriageRow>(&sql)
                    .bind(owner_user_id)
                    .bind(limit.clamp(1, 200))
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter()
                    .map(|r| {
                        Ok(TriageRunItem {
                            run: r.run.decode()?,
                            automation_slug: r.automation_slug,
                            automation_title: r.automation_title,
                            automation_state: super::types::AutomationState::parse(
                                &r.automation_state,
                            )?,
                        })
                    })
                    .collect()
            }

            pub(super) async fn list_admitted_automation_runs(
                &self,
                limit: i64,
            ) -> Result<Vec<AutomationRunRecord>> {
                let sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs \
                     WHERE state = 'admitted' \
                     ORDER BY created_at_ms ASC,id ASC LIMIT 32 OFFSET $1"
                );

                let mut offset = 0_i64;
                let mut accepted = Vec::new();
                let wanted = usize::try_from(limit.clamp(1, 200))?;
                loop {
                    let rows = sql::query_as::<_, RunRow>(&sql)
                        .bind(offset)
                        .fetch_all(&self.pool)
                        .await?;
                    let count = rows.len();
                    for row in rows {
                        let item = row.decode()?;

                        if self.grantable(&item.revision_id, Some(&item.id)).await? {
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

            pub(super) async fn list_stopping_automation_runs(
                &self,
                limit: i64,
            ) -> Result<Vec<AutomationRunRecord>> {
                let sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs \
                     WHERE state = 'stopping' \
                     ORDER BY updated_at_ms ASC LIMIT $1"
                );
                let rows = sql::query_as::<_, RunRow>(&sql)
                    .bind(limit.clamp(1, 200))
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(RunRow::decode).collect()
            }

            pub(super) async fn due_deferred_automation_runs(
                &self,
                now_ms: i64,
                limit: i64,
            ) -> Result<Vec<AutomationRunRecord>> {
                let sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs \
                     WHERE state IN ('deferred_quota', 'deferred_capacity') \
                       AND deferred_until_ms IS NOT NULL AND deferred_until_ms <= $1 \
                     ORDER BY deferred_until_ms ASC,id ASC LIMIT 32 OFFSET $2"
                );

                let mut offset = 0_i64;
                let mut accepted = Vec::new();
                let wanted = usize::try_from(limit.clamp(1, 200))?;
                loop {
                    let rows = sql::query_as::<_, RunRow>(&sql)
                        .bind(now_ms)
                        .bind(offset)
                        .fetch_all(&self.pool)
                        .await?;
                    let count = rows.len();
                    for row in rows {
                        let item = row.decode()?;

                        if self.grantable(&item.revision_id, Some(&item.id)).await? {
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

            pub(super) async fn active_automation_runs_for_recovery(&self) -> Result<Vec<AutomationRunRecord>> {
                let sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs \
                     WHERE state IN ('preflight_running', 'session_starting', 'running', \
                                     'awaiting_input', 'stopping', 'settling') \
                     ORDER BY created_at_ms ASC"
                );
                let rows = sql::query_as::<_, RunRow>(&sql)
                    .fetch_all(&self.pool)
                    .await?;
                let mut accepted = Vec::new();
                for row in rows {
                    let run = row.decode()?;
                    if matches!(run.state, RunState::Stopping | RunState::Settling)
                        || self.grantable(&run.revision_id, Some(&run.id)).await?
                    {
                        accepted.push(run);
                    }
                }
                Ok(accepted)
            }

            pub(super) async fn list_pending_automation_fences(
                &self,
                machine_id: Option<&str>,
                limit: i64,
            ) -> Result<Vec<AutomationMachineFenceRecord>> {
                let rows = if let Some(mid) = machine_id {
                    sql::query_as::<_, FenceRow>(
                        "SELECT run_id, machine_id, fence_kind, state, created_at_ms, updated_at_ms \
                         FROM automation_machine_fences \
                         WHERE state = 'pending' AND machine_id = $1 \
                         ORDER BY created_at_ms ASC LIMIT $2",
                    )
                    .bind(mid)
                    .bind(limit.clamp(1, 200))
                    .fetch_all(&self.pool)
                    .await?
                } else {
                    sql::query_as::<_, FenceRow>(
                        "SELECT run_id, machine_id, fence_kind, state, created_at_ms, updated_at_ms \
                         FROM automation_machine_fences \
                         WHERE state = 'pending' \
                         ORDER BY created_at_ms ASC LIMIT $1",
                    )
                    .bind(limit.clamp(1, 200))
                    .fetch_all(&self.pool)
                    .await?
                };
                Ok(rows
                    .into_iter()
                    .map(|r| AutomationMachineFenceRecord {
                        run_id: r.run_id,
                        machine_id: r.machine_id,
                        fence_kind: r.fence_kind,
                        state: r.state,
                        created_at_ms: r.created_at_ms,
                        updated_at_ms: r.updated_at_ms,
                    })
                    .collect())
            }

            pub(super) async fn confirm_automation_fence(
                &self,
                run_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let res = sql::query(&format!(
                    "UPDATE automation_machine_fences \
                     SET state = 'confirmed', updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE run_id = $2 AND state = 'pending'",
                    $max_fn
                ))
                .bind(now_ms)
                .bind(run_id)
                .execute(&self.pool)
                .await?;
                Ok(res.rows_affected() > 0)
            }
        }
    };
}

automation_run_reads_impl!(PostgresStorage, "GREATEST");
automation_run_reads_impl!(SqliteStorage, "MAX");
