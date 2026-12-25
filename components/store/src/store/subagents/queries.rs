//! PostgreSQL and SQLite query implementations for durable Tier B subagents
//! (`subagent_definitions`, `subagent_sessions`, `subagent_turns`, `subagent_notices`).

use crate::store::observed_sql as sql;
use crate::store::session_fence::HAS_LEFT;
use anyhow::Result;

use super::types::{
    AdmitSubagentStart, AdmitSubagentStartOutcome, AdmitSubagentTurn, AdmitSubagentTurnOutcome,
    DESCRIPTION_MAX_BYTES, ERROR_MAX_BYTES, MAX_ACTIVE_TIER_B_PER_PARENT,
    MAX_DEFINED_TYPES_PER_PARENT, MAX_TOTAL_TIER_B_PER_PARENT, NOTICE_TEXT_MAX_BYTES,
    PROMPT_PREVIEW_MAX_BYTES, REPORT_MAX_BYTES, ROLE_MAX_BYTES, SYSTEM_PROMPT_MAX_BYTES,
    SettleSubagentTurn, SubagentCleanupState, SubagentDefinitionRecord, SubagentNoticeRecord,
    SubagentSessionRecord, SubagentState, SubagentTurnRecord, SubagentTurnState,
    SubagentWorkspaceMode, UpsertSubagentDefinition, UpsertSubagentDefinitionOutcome,
    completion_id_for_subagent_turn,
};
use crate::store::NoticeDeliveryState;
use crate::store::background_commands::sanitize_store_text;
use crate::store::child_capacity::{
    MachineChildCapRejection, check_account_active_pg, check_account_active_sqlite,
    check_machine_child_caps_pg, check_machine_child_caps_sqlite, lock_runtime_machine_cap_pg,
    lock_runtime_machine_cap_sqlite,
};
use crate::store::{PostgresStorage, SqliteStorage, workflows::rules::Load};

const DEF_COLS: &str = "parent_session_id, name, description, system_prompt, \
    enable_write_tools, enable_mcp_tools, created_at_ms, updated_at_ms";

const SESSION_COLS: &str = "subagent_id, parent_session_id, child_session_id, operation_id, \
    args_hash, owner_user_id, provider_account_id, runtime_machine_id, target_machine_id, \
    type_name, role, workspace_mode, workspace_path, branch_name, model, enable_write_tools, \
    enable_mcp_tools, state, cleanup_state, turn_count, active_turn_seq, snapshot_revision, \
    last_report, last_error, clear_generation, created_at_ms, updated_at_ms, killed_at_ms";

const TURN_COLS: &str = "subagent_id, turn_seq, operation_id, args_hash, prompt_preview, \
    state, report, error, created_at_ms, finished_at_ms, delivery_worker_epoch, delivery_turn_id, delivery_cmid, \
    cancel_operation_id, cancel_requested_at_ms, cancel_state, cancel_error";

const NOTICE_COLS: &str = "completion_id, subagent_id, turn_seq, parent_session_id, \
    clear_generation, state, dispatch_started_at_ms, dispatch_command_id, \
    dispatch_worker_epoch, echo_seq, reason, last_undelivered_key, notice_text, \
    created_at_ms, updated_at_ms";

#[derive(sqlx::FromRow)]
struct DefRow {
    parent_session_id: String,
    name: String,
    description: String,
    system_prompt: String,
    enable_write_tools: bool,
    enable_mcp_tools: bool,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl DefRow {
    fn decode(self) -> SubagentDefinitionRecord {
        SubagentDefinitionRecord {
            parent_session_id: self.parent_session_id,
            name: self.name,
            description: self.description,
            system_prompt: self.system_prompt,
            enable_write_tools: self.enable_write_tools,
            enable_mcp_tools: self.enable_mcp_tools,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    subagent_id: String,
    parent_session_id: String,
    child_session_id: String,
    operation_id: String,
    args_hash: String,
    owner_user_id: String,
    provider_account_id: String,
    runtime_machine_id: String,
    target_machine_id: String,
    type_name: String,
    role: String,
    workspace_mode: String,
    workspace_path: String,
    branch_name: Option<String>,
    model: Option<String>,
    enable_write_tools: bool,
    enable_mcp_tools: bool,
    state: String,
    cleanup_state: String,
    turn_count: i64,
    active_turn_seq: i64,
    snapshot_revision: i64,
    last_report: Option<String>,
    last_error: Option<String>,
    clear_generation: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
    killed_at_ms: Option<i64>,
}

impl SessionRow {
    fn decode(self) -> Result<SubagentSessionRecord> {
        Ok(SubagentSessionRecord {
            subagent_id: self.subagent_id,
            parent_session_id: self.parent_session_id,
            child_session_id: self.child_session_id,
            operation_id: self.operation_id,
            args_hash: self.args_hash,
            owner_user_id: self.owner_user_id,
            provider_account_id: self.provider_account_id,
            runtime_machine_id: self.runtime_machine_id,
            target_machine_id: self.target_machine_id,
            type_name: self.type_name,
            role: self.role,
            workspace_mode: SubagentWorkspaceMode::parse(&self.workspace_mode)?,
            workspace_path: self.workspace_path,
            branch_name: self.branch_name,
            model: self.model,
            enable_write_tools: self.enable_write_tools,
            enable_mcp_tools: self.enable_mcp_tools,
            state: SubagentState::parse(&self.state)?,
            cleanup_state: SubagentCleanupState::parse(&self.cleanup_state)?,
            turn_count: self.turn_count,
            active_turn_seq: self.active_turn_seq,
            snapshot_revision: self.snapshot_revision,
            last_report: self.last_report,
            last_error: self.last_error,
            clear_generation: self.clear_generation,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            killed_at_ms: self.killed_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct TurnRow {
    subagent_id: String,
    turn_seq: i64,
    operation_id: String,
    args_hash: String,
    prompt_preview: String,
    state: String,
    report: Option<String>,
    error: Option<String>,
    created_at_ms: i64,
    finished_at_ms: Option<i64>,
    delivery_worker_epoch: Option<String>,
    delivery_turn_id: Option<String>,
    delivery_cmid: Option<String>,
    cancel_operation_id: Option<String>,
    cancel_requested_at_ms: Option<i64>,
    cancel_state: Option<String>,
    cancel_error: Option<String>,
}

impl TurnRow {
    fn decode(self) -> Result<SubagentTurnRecord> {
        Ok(SubagentTurnRecord {
            subagent_id: self.subagent_id,
            turn_seq: self.turn_seq,
            operation_id: self.operation_id,
            args_hash: self.args_hash,
            prompt_preview: self.prompt_preview,
            state: SubagentTurnState::parse(&self.state)?,
            report: self.report,
            error: self.error,
            created_at_ms: self.created_at_ms,
            finished_at_ms: self.finished_at_ms,
            delivery_worker_epoch: self.delivery_worker_epoch,
            delivery_turn_id: self.delivery_turn_id,
            delivery_cmid: self.delivery_cmid,
            cancel_operation_id: self.cancel_operation_id,
            cancel_requested_at_ms: self.cancel_requested_at_ms,
            cancel_state: self.cancel_state,
            cancel_error: self.cancel_error,
        })
    }
}

#[derive(sqlx::FromRow)]
struct NoticeRow {
    completion_id: String,
    subagent_id: String,
    turn_seq: i64,
    parent_session_id: String,
    clear_generation: i64,
    state: String,
    dispatch_started_at_ms: Option<i64>,
    dispatch_command_id: Option<String>,
    dispatch_worker_epoch: Option<String>,
    echo_seq: Option<i64>,
    reason: Option<String>,
    last_undelivered_key: Option<String>,
    notice_text: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl NoticeRow {
    fn decode(self) -> Result<SubagentNoticeRecord> {
        let state = match self.state.as_str() {
            "enqueued" => NoticeDeliveryState::Enqueued,
            "accepted" => NoticeDeliveryState::Accepted,
            "consumed" => NoticeDeliveryState::Consumed,
            "unknown" => NoticeDeliveryState::Unknown,
            other => anyhow::bail!("unknown subagent_notices state {other:?}"),
        };
        Ok(SubagentNoticeRecord {
            completion_id: self.completion_id,
            subagent_id: self.subagent_id,
            turn_seq: self.turn_seq,
            parent_session_id: self.parent_session_id,
            clear_generation: self.clear_generation,
            state,
            dispatch_started_at_ms: self.dispatch_started_at_ms,
            dispatch_command_id: self.dispatch_command_id,
            dispatch_worker_epoch: self.dispatch_worker_epoch,
            echo_seq: self.echo_seq.map(u64::try_from).transpose()?,
            reason: self.reason,
            last_undelivered_key: self.last_undelivered_key,
            notice_text: self.notice_text,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

macro_rules! subagent_queries_impl {
    (
        $backend:ty,
        $db:ty,
        $begin:literal,
        $max_fn:literal,
        $for_update:literal,
        $deleted_col:literal,
        $lock_cap_fn:path,
        $check_account_fn:path,
        $check_machine_caps_fn:path
    ) => {
        impl $backend {
            pub(super) async fn upsert_subagent_definition(
                &self,
                req: UpsertSubagentDefinition,
            ) -> Result<UpsertSubagentDefinitionOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::upsert_subagent_definition").await?;
                let exists: Option<i32> = sql::query_scalar(
                    "SELECT 1 FROM subagent_definitions WHERE parent_session_id = $1 AND name = $2",
                )
                .bind(&req.parent_session_id)
                .bind(&req.name)
                .fetch_optional(&mut *tx)
                .await?;
                if exists.is_none() {
                    let count: i64 = sql::query_scalar(
                        "SELECT COUNT(*) FROM subagent_definitions WHERE parent_session_id = $1",
                    )
                    .bind(&req.parent_session_id)
                    .fetch_one(&mut *tx)
                    .await?;
                    if count >= MAX_DEFINED_TYPES_PER_PARENT {
                        sql::rollback(tx).await?;
                        return Ok(UpsertSubagentDefinitionOutcome::CapacityExceeded);
                    }
                }
                let description = sanitize_store_text(&req.description, DESCRIPTION_MAX_BYTES);
                let system_prompt =
                    sanitize_store_text(&req.system_prompt, SYSTEM_PROMPT_MAX_BYTES);
                let sql = format!(
                    "INSERT INTO subagent_definitions \
                     (parent_session_id, name, description, system_prompt, \
                      enable_write_tools, enable_mcp_tools, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $7) \
                     ON CONFLICT (parent_session_id, name) DO UPDATE SET \
                      description = excluded.description, \
                      system_prompt = excluded.system_prompt, \
                      enable_write_tools = excluded.enable_write_tools, \
                      enable_mcp_tools = excluded.enable_mcp_tools, \
                      updated_at_ms = {}(subagent_definitions.updated_at_ms + 1, excluded.updated_at_ms) \
                     RETURNING {DEF_COLS}",
                    $max_fn
                );
                let row = sql::query_as::<_, DefRow>(&sql)
                    .bind(&req.parent_session_id)
                    .bind(&req.name)
                    .bind(&description)
                    .bind(&system_prompt)
                    .bind(req.enable_write_tools)
                    .bind(req.enable_mcp_tools)
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(UpsertSubagentDefinitionOutcome::Saved(row.decode()))
            }

            pub(super) async fn get_subagent_definition(
                &self,
                parent_session_id: &str,
                name: &str,
            ) -> Result<Option<SubagentDefinitionRecord>> {
                let sql = format!(
                    "SELECT {DEF_COLS} FROM subagent_definitions \
                     WHERE parent_session_id = $1 AND name = $2"
                );
                let row = sql::query_as::<_, DefRow>(&sql)
                    .bind(parent_session_id)
                    .bind(name)
                    .fetch_optional(&self.pool)
                    .await?;
                Ok(row.map(DefRow::decode))
            }

            pub(super) async fn list_subagent_definitions(
                &self,
                parent_session_id: &str,
            ) -> Result<Vec<SubagentDefinitionRecord>> {
                let sql = format!(
                    "SELECT {DEF_COLS} FROM subagent_definitions \
                     WHERE parent_session_id = $1 ORDER BY name ASC"
                );
                let rows = sql::query_as::<_, DefRow>(&sql)
                    .bind(parent_session_id)
                    .fetch_all(&self.pool)
                    .await?;
                Ok(rows.into_iter().map(DefRow::decode).collect())
            }

            pub(super) async fn admit_subagent_start(
                &self,
                req: AdmitSubagentStart,
                moved: Option<Load>,
            ) -> Result<AdmitSubagentStartOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::admit_subagent_start").await?;
                // Global lock order step 1: per-runtime-machine advisory lock.
                $lock_cap_fn(&mut tx, &req.runtime_machine_id).await?;
                let replay_sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions \
                     WHERE parent_session_id = $1 AND operation_id = $2"
                );
                if let Some(existing) = sql::query_as::<_, SessionRow>(&replay_sql)
                    .bind(&req.parent_session_id)
                    .bind(&req.operation_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let record = existing.decode()?;
                    sql::commit(tx).await?;
                    return Ok(if record.args_hash == req.args_hash {
                        AdmitSubagentStartOutcome::Replayed(Box::new(record))
                    } else {
                        AdmitSubagentStartOutcome::OperationConflict
                    });
                }
                // Global lock order step 2: provider account registry & control state.
                if !$check_account_fn(
                    &mut tx,
                    &req.owner_user_id,
                    &req.provider_account_id,
                )
                .await?
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSubagentStartOutcome::AccountUnavailable);
                }
                // Global lock order step 3: parent session row lock.
                let session_sql = concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND ",
                    $deleted_col,
                    " IS NULL AND trashed_at_ms IS NULL",
                    $for_update
                );
                let parent_ok: Option<String> = sql::query_scalar(session_sql)
                    .bind(&req.parent_session_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if parent_ok.is_none() {
                    sql::rollback(tx).await?;
                    anyhow::bail!("parent session does not exist or is deleted");
                }
                let left: bool = sql::query_scalar(HAS_LEFT)
                    .bind(&req.parent_session_id)
                    .fetch_one(&mut *tx)
                    .await?;
                if left {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSubagentStartOutcome::ParentHasMoved);
                }
                // Global lock order step 4: unified capacity counts & insert.
                if let Some(limit) = Self::check_start_caps_tx(
                    &mut tx,
                    &req.parent_session_id,
                    &req.runtime_machine_id,
                    moved,
                )
                .await?
                {
                    sql::rollback(tx).await?;
                    return Ok(limit);
                }
                let record = Self::insert_subagent_start_tx(&mut tx, &req).await?;
                sql::commit(tx).await?;
                Ok(AdmitSubagentStartOutcome::Admitted(Box::new(record)))
            }

            async fn check_start_caps_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                parent_session_id: &str,
                runtime_machine_id: &str,
                moved: Option<Load>,
            ) -> Result<Option<AdmitSubagentStartOutcome>> {
                let parent_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM subagent_sessions \
                     WHERE parent_session_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(parent_session_id)
                .fetch_one(&mut **tx)
                .await?;
                if parent_active >= MAX_ACTIVE_TIER_B_PER_PARENT {
                    return Ok(Some(AdmitSubagentStartOutcome::ParentActiveLimit));
                }
                let parent_total: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM subagent_sessions \
                     WHERE parent_session_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
                )
                .bind(parent_session_id)
                .fetch_one(&mut **tx)
                .await?;
                if parent_total >= MAX_TOTAL_TIER_B_PER_PARENT {
                    return Ok(Some(AdmitSubagentStartOutcome::ParentTotalLimit));
                }
                if let Some(rej) =
                    $check_machine_caps_fn(tx, runtime_machine_id, 1, 1, moved).await?
                {
                    return Ok(Some(match rej {
                        MachineChildCapRejection::ActiveLimit => {
                            AdmitSubagentStartOutcome::MachineActiveLimit
                        }
                        MachineChildCapRejection::TotalLimit => {
                            AdmitSubagentStartOutcome::MachineTotalLimit
                        }
                    }));
                }
                Ok(None)
            }

            async fn insert_subagent_start_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                req: &AdmitSubagentStart,
            ) -> Result<SubagentSessionRecord> {
                let role = sanitize_store_text(&req.role, ROLE_MAX_BYTES);
                let prompt_preview =
                    sanitize_store_text(&req.prompt_preview, PROMPT_PREVIEW_MAX_BYTES);
                let insert_sql = format!(
                    "INSERT INTO subagent_sessions \
                     (subagent_id, parent_session_id, child_session_id, operation_id, args_hash, \
                      owner_user_id, provider_account_id, runtime_machine_id, target_machine_id, \
                      type_name, role, workspace_mode, workspace_path, branch_name, model, \
                      enable_write_tools, enable_mcp_tools, state, cleanup_state, turn_count, \
                      active_turn_seq, snapshot_revision, clear_generation, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, '', NULL, $13, \
                             $14, $15, 'starting', 'unconfirmed', 1, 1, 0, $16, $17, $17) \
                     RETURNING {SESSION_COLS}"
                );
                let row = sql::query_as::<_, SessionRow>(&insert_sql)
                    .bind(&req.subagent_id)
                    .bind(&req.parent_session_id)
                    .bind(&req.child_session_id)
                    .bind(&req.operation_id)
                    .bind(&req.args_hash)
                    .bind(&req.owner_user_id)
                    .bind(&req.provider_account_id)
                    .bind(&req.runtime_machine_id)
                    .bind(&req.target_machine_id)
                    .bind(&req.type_name)
                    .bind(&role)
                    .bind(req.workspace_mode.as_str())
                    .bind(req.model.as_deref())
                    .bind(req.enable_write_tools)
                    .bind(req.enable_mcp_tools)
                    .bind(req.clear_generation)
                    .bind(req.now_ms)
                    .fetch_one(&mut **tx)
                    .await?;
                sql::query(
                    "INSERT INTO subagent_turns \
                     (subagent_id, turn_seq, operation_id, args_hash, prompt_preview, state, created_at_ms) \
                     VALUES ($1, 1, $2, $3, $4, 'starting', $5)",
                )
                .bind(&req.subagent_id)
                .bind(&req.operation_id)
                .bind(&req.args_hash)
                .bind(&prompt_preview)
                .bind(req.now_ms)
                .execute(&mut **tx)
                .await?;
                row.decode()
            }

            async fn check_turn_active_limits_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                parent_session_id: &str,
                runtime_machine_id: &str,
                moved: Option<Load>,
            ) -> Result<Option<AdmitSubagentTurnOutcome>> {
                let parent_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM subagent_sessions \
                     WHERE parent_session_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(parent_session_id)
                .fetch_one(&mut **tx)
                .await?;
                if parent_active >= MAX_ACTIVE_TIER_B_PER_PARENT {
                    return Ok(Some(AdmitSubagentTurnOutcome::ParentActiveLimit));
                }
                if $check_machine_caps_fn(tx, runtime_machine_id, 1, 0, moved)
                    .await?
                    .is_some()
                {
                    return Ok(Some(AdmitSubagentTurnOutcome::MachineActiveLimit));
                }
                Ok(None)
            }

            async fn insert_subagent_turn_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                req: &AdmitSubagentTurn,
                next_seq: i64,
            ) -> Result<(SubagentSessionRecord, SubagentTurnRecord)> {
                let prompt_preview =
                    sanitize_store_text(&req.prompt_preview, PROMPT_PREVIEW_MAX_BYTES);
                let upd_sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = 'running', turn_count = turn_count + 1, active_turn_seq = $2, \
                         snapshot_revision = snapshot_revision + 1, last_error = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE subagent_id = $1 AND state = 'idle' \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let updated = sql::query_as::<_, SessionRow>(&upd_sql)
                    .bind(&req.subagent_id)
                    .bind(next_seq)
                    .bind(req.now_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()?;
                let ins_turn_sql = format!(
                    "INSERT INTO subagent_turns \
                     (subagent_id, turn_seq, operation_id, args_hash, prompt_preview, state, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, 'running', $6) \
                     RETURNING {TURN_COLS}"
                );
                let turn = sql::query_as::<_, TurnRow>(&ins_turn_sql)
                    .bind(&req.subagent_id)
                    .bind(next_seq)
                    .bind(&req.operation_id)
                    .bind(&req.args_hash)
                    .bind(&prompt_preview)
                    .bind(req.now_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()?;
                Ok((updated, turn))
            }

            #[allow(clippy::too_many_lines)]
            pub(super) async fn admit_subagent_turn(
                &self,
                req: AdmitSubagentTurn,
                moved: Option<Load>,
            ) -> Result<AdmitSubagentTurnOutcome> {
                // Pre-read immutable machine/account fields outside the lock tx so
                // step 1 (machine advisory lock) and step 2 (account registry lock)
                // precede step 3 (`subagent_sessions FOR UPDATE`).
                let pre: Option<(String, String, String)> = sql::query_as(
                    "SELECT runtime_machine_id, owner_user_id, provider_account_id \
                     FROM subagent_sessions \
                     WHERE parent_session_id = $1 AND subagent_id = $2",
                )
                .bind(&req.parent_session_id)
                .bind(&req.subagent_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some((runtime_machine_id, owner_user_id, provider_account_id)) = pre else {
                    return Ok(AdmitSubagentTurnOutcome::NotFound);
                };

                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::admit_subagent_turn").await?;
                // Global lock order step 1: per-runtime-machine advisory lock.
                $lock_cap_fn(&mut tx, &runtime_machine_id).await?;
                let turn_replay_sql = format!(
                    "SELECT {TURN_COLS} FROM subagent_turns \
                     WHERE subagent_id = $1 AND operation_id = $2"
                );
                if let Some(existing_turn) = sql::query_as::<_, TurnRow>(&turn_replay_sql)
                    .bind(&req.subagent_id)
                    .bind(&req.operation_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let sel_plain = format!(
                        "SELECT {SESSION_COLS} FROM subagent_sessions \
                         WHERE parent_session_id = $1 AND subagent_id = $2"
                    );
                    let Some(row) = sql::query_as::<_, SessionRow>(&sel_plain)
                        .bind(&req.parent_session_id)
                        .bind(&req.subagent_id)
                        .fetch_optional(&mut *tx)
                        .await?
                    else {
                        sql::rollback(tx).await?;
                        return Ok(AdmitSubagentTurnOutcome::NotFound);
                    };
                    let current = row.decode()?;
                    let turn = existing_turn.decode()?;
                    sql::commit(tx).await?;
                    return Ok(if turn.args_hash == req.args_hash {
                        AdmitSubagentTurnOutcome::Replayed {
                            session: Box::new(current),
                            turn,
                        }
                    } else {
                        AdmitSubagentTurnOutcome::OperationConflict
                    });
                }
                // Global lock order step 2: provider account registry & control state.
                if !$check_account_fn(&mut tx, &owner_user_id, &provider_account_id).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSubagentTurnOutcome::AccountUnavailable);
                }
                // Serialize the parent's reversible Trash with child admission
                // before acquiring the child session lock.
                let parent: Option<String> = sql::query_scalar(concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND trashed_at_ms IS NULL AND ",
                    $deleted_col, " IS NULL", $for_update,
                )).bind(&req.parent_session_id).fetch_optional(&mut *tx).await?;
                if parent.is_none() {
                    anyhow::bail!("parent session does not exist, was deleted, or is in Trash");
                }
                // Global lock order step 3: subagent session row lock.
                let sel_sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions \
                     WHERE parent_session_id = $1 AND subagent_id = $2{}",
                    $for_update
                );
                let Some(row) = sql::query_as::<_, SessionRow>(&sel_sql)
                    .bind(&req.parent_session_id)
                    .bind(&req.subagent_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSubagentTurnOutcome::NotFound);
                };
                let current = row.decode()?;
                let state_refusal = match current.state {
                    SubagentState::Idle => None,
                    SubagentState::Starting | SubagentState::Running => {
                        Some(AdmitSubagentTurnOutcome::Busy)
                    }
                    SubagentState::Killed | SubagentState::Stopping => {
                        Some(AdmitSubagentTurnOutcome::Killed)
                    }
                    SubagentState::Failed => Some(AdmitSubagentTurnOutcome::NotReusable),
                };
                if let Some(refusal) = state_refusal {
                    sql::rollback(tx).await?;
                    return Ok(refusal);
                }
                // Global lock order step 4: unified capacity counts & insert.
                if let Some(limit) = Self::check_turn_active_limits_tx(
                    &mut tx,
                    &req.parent_session_id,
                    &current.runtime_machine_id,
                    moved,
                )
                .await?
                {
                    sql::rollback(tx).await?;
                    return Ok(limit);
                }
                let (updated, turn) =
                    Self::insert_subagent_turn_tx(&mut tx, &req, current.active_turn_seq + 1)
                        .await?;
                sql::commit(tx).await?;
                Ok(AdmitSubagentTurnOutcome::Admitted {
                    session: Box::new(updated),
                    turn,
                })
            }

            pub(super) async fn mark_subagent_running(
                &self,
                subagent_id: &str,
                expected_turn_seq: i64,
                workspace_path: Option<&str>,
                branch_name: Option<&str>,
                now_ms: i64,
            ) -> Result<Option<SubagentSessionRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::mark_subagent_running").await?;
                let upd_sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = 'running', \
                         workspace_path = COALESCE($3, workspace_path), \
                         branch_name = COALESCE($4, branch_name), \
                         snapshot_revision = snapshot_revision + 1, \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE subagent_id = $1 AND active_turn_seq = $2 AND state = 'starting' \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, SessionRow>(&upd_sql)
                    .bind(subagent_id)
                    .bind(expected_turn_seq)
                    .bind(workspace_path)
                    .bind(branch_name)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                sql::query(
                    "UPDATE subagent_turns SET state = 'running' \
                     WHERE subagent_id = $1 AND turn_seq = $2 AND state = 'starting'",
                )
                .bind(subagent_id)
                .bind(expected_turn_seq)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(Some(row.decode()?))
            }

            pub(super) async fn settle_subagent_turn(
                &self,
                req: SettleSubagentTurn,
            ) -> Result<Option<SubagentSessionRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::settle_subagent_turn").await?;
                let report = req
                    .report
                    .as_deref()
                    .map(|text| sanitize_store_text(text, REPORT_MAX_BYTES));
                let error = req
                    .error
                    .as_deref()
                    .map(|text| sanitize_store_text(text, ERROR_MAX_BYTES));
                let upd_sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = $3, last_report = COALESCE($4, last_report), last_error = $5, \
                         snapshot_revision = snapshot_revision + 1, \
                         updated_at_ms = {}(updated_at_ms + 1, $6) \
                     WHERE subagent_id = $1 AND active_turn_seq = $2 AND state = 'running' \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, SessionRow>(&upd_sql)
                    .bind(&req.subagent_id)
                    .bind(req.expected_turn_seq)
                    .bind(req.next_session_state.as_str())
                    .bind(report.as_deref())
                    .bind(error.as_deref())
                    .bind(req.now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                let settled = row.decode()?;
                sql::query(
                    "UPDATE subagent_turns \
                     SET state = $3, report = $4, error = $5, finished_at_ms = $6, \
                         cancel_state = CASE WHEN cancel_operation_id IS NOT NULL THEN 'settled' ELSE NULL END \
                     WHERE subagent_id = $1 AND turn_seq = $2",
                )
                .bind(&req.subagent_id)
                .bind(req.expected_turn_seq)
                .bind(req.turn_state.as_str())
                .bind(report.as_deref())
                .bind(error.as_deref())
                .bind(req.now_ms)
                .execute(&mut *tx)
                .await?;
                if let Some(notice_raw) = req.notice_text.as_deref()
                    && settled.clear_generation == req.current_parent_clear_generation
                {
                    let completion_id = completion_id_for_subagent_turn(
                        &req.subagent_id,
                        req.expected_turn_seq,
                    );
                    let notice_text = sanitize_store_text(notice_raw, NOTICE_TEXT_MAX_BYTES);
                    sql::query(
                        "INSERT INTO subagent_notices \
                         (completion_id, subagent_id, turn_seq, parent_session_id, \
                          clear_generation, state, notice_text, created_at_ms, updated_at_ms) \
                         VALUES ($1, $2, $3, $4, $5, 'enqueued', $6, $7, $7) \
                         ON CONFLICT (completion_id) DO NOTHING",
                    )
                    .bind(&completion_id)
                    .bind(&req.subagent_id)
                    .bind(req.expected_turn_seq)
                    .bind(&settled.parent_session_id)
                    .bind(settled.clear_generation)
                    .bind(&notice_text)
                    .bind(req.now_ms)
                    .execute(&mut *tx)
                    .await?;
                }
                sql::commit(tx).await?;
                Ok(Some(settled))
            }

            pub(super) async fn mark_subagent_stopping(
                &self,
                parent_session_id: &str,
                subagent_id: &str,
                now_ms: i64,
            ) -> Result<Option<SubagentSessionRecord>> {
                let sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = 'stopping', snapshot_revision = snapshot_revision + 1, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 AND subagent_id = $2 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let row = sql::query_as::<_, SessionRow>(&sql)
                    .bind(parent_session_id)
                    .bind(subagent_id)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SessionRow::decode).transpose()
            }

            pub(super) async fn mark_all_subagents_stopping_for_parent(
                &self,
                parent_session_id: &str,
                now_ms: i64,
            ) -> Result<Vec<SubagentSessionRecord>> {
                let sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = 'stopping', snapshot_revision = snapshot_revision + 1, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE parent_session_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let rows = sql::query_as::<_, SessionRow>(&sql)
                    .bind(parent_session_id)
                    .bind(now_ms)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(SessionRow::decode).collect()
            }

            pub(super) async fn confirm_subagent_killed(
                &self,
                subagent_id: &str,
                now_ms: i64,
            ) -> Result<Option<SubagentSessionRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::confirm_subagent_killed").await?;
                let sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = 'killed', cleanup_state = 'confirmed', \
                         snapshot_revision = snapshot_revision + 1, \
                         killed_at_ms = COALESCE(killed_at_ms, $2), \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE subagent_id = $1 \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, SessionRow>(&sql)
                    .bind(subagent_id)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                sql::query(
                    "UPDATE subagent_turns SET state = 'stopped', finished_at_ms = COALESCE(finished_at_ms, $2) \
                     WHERE subagent_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(subagent_id)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
                sql::query(
                    &format!(
                        "UPDATE subagent_notices \
                         SET state = 'consumed', reason = 'subagent_killed', \
                             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
                             dispatch_worker_epoch = NULL, \
                             updated_at_ms = {}(updated_at_ms + 1, $2) \
                         WHERE subagent_id = $1 AND state = 'enqueued'",
                        $max_fn
                    ),
                )
                .bind(subagent_id)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(Some(row.decode()?))
            }

            pub(super) async fn mark_subagent_failed_confirmed(
                &self,
                subagent_id: &str,
                error: &str,
                now_ms: i64,
            ) -> Result<Option<SubagentSessionRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "subagents::mark_subagent_failed_confirmed").await?;
                let cleaned_error = sanitize_store_text(error, ERROR_MAX_BYTES);
                let sql = format!(
                    "UPDATE subagent_sessions \
                     SET state = 'failed', cleanup_state = 'confirmed', \
                         last_error = $2, snapshot_revision = snapshot_revision + 1, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE subagent_id = $1 AND state <> 'killed' \
                     RETURNING {SESSION_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, SessionRow>(&sql)
                    .bind(subagent_id)
                    .bind(&cleaned_error)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                sql::query(
                    "UPDATE subagent_turns \
                     SET state = 'failed', error = $2, finished_at_ms = COALESCE(finished_at_ms, $3) \
                     WHERE subagent_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(subagent_id)
                .bind(&cleaned_error)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(Some(row.decode()?))
            }

            pub(super) async fn subagent_session(
                &self,
                parent_session_id: &str,
                subagent_id: &str,
            ) -> Result<Option<SubagentSessionRecord>> {
                let sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions \
                     WHERE parent_session_id = $1 AND subagent_id = $2"
                );
                let row = sql::query_as::<_, SessionRow>(&sql)
                    .bind(parent_session_id)
                    .bind(subagent_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SessionRow::decode).transpose()
            }

            pub(super) async fn subagent_session_by_id(
                &self,
                subagent_id: &str,
            ) -> Result<Option<SubagentSessionRecord>> {
                let sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions WHERE subagent_id = $1"
                );
                let row = sql::query_as::<_, SessionRow>(&sql)
                    .bind(subagent_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SessionRow::decode).transpose()
            }

            pub(super) async fn subagent_session_by_child(
                &self,
                child_session_id: &str,
            ) -> Result<Option<SubagentSessionRecord>> {
                let sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions WHERE child_session_id = $1"
                );
                let row = sql::query_as::<_, SessionRow>(&sql)
                    .bind(child_session_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SessionRow::decode).transpose()
            }

            pub(super) async fn list_subagent_sessions(
                &self,
                parent_session_id: &str,
            ) -> Result<Vec<SubagentSessionRecord>> {
                let sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions \
                     WHERE parent_session_id = $1 ORDER BY created_at_ms ASC, subagent_id ASC"
                );
                let rows = sql::query_as::<_, SessionRow>(&sql)
                    .bind(parent_session_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(SessionRow::decode).collect()
            }

            pub(super) async fn subagent_turn(
                &self, id: &str, seq: i64,
            ) -> Result<Option<SubagentTurnRecord>> {
                let sql = format!("SELECT {TURN_COLS} FROM subagent_turns WHERE subagent_id = $1 AND turn_seq = $2");
                let row = sql::query_as::<_, TurnRow>(&sql).bind(id).bind(seq).fetch_optional(&self.pool).await?;
                row.map(TurnRow::decode).transpose()
            }

            pub(super) async fn list_subagent_turns(
                &self,
                subagent_id: &str,
            ) -> Result<Vec<SubagentTurnRecord>> {
                let sql = format!(
                    "SELECT {TURN_COLS} FROM subagent_turns \
                     WHERE subagent_id = $1 ORDER BY turn_seq ASC"
                );
                let rows = sql::query_as::<_, TurnRow>(&sql)
                    .bind(subagent_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(TurnRow::decode).collect()
            }

            pub(super) async fn subagent_notice(
                &self,
                parent_session_id: &str,
                completion_id: &str,
            ) -> Result<Option<SubagentNoticeRecord>> {
                let sql = format!(
                    "SELECT {NOTICE_COLS} FROM subagent_notices \
                     WHERE parent_session_id = $1 AND completion_id = $2"
                );
                let row = sql::query_as::<_, NoticeRow>(&sql)
                    .bind(parent_session_id)
                    .bind(completion_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(NoticeRow::decode).transpose()
            }

            pub(super) async fn withdraw_subagent_notices_up_to(
                &self,
                parent_session_id: &str,
                subagent_id: &str,
                max_turn_seq: i64,
                reason: &str,
                now_ms: i64,
            ) -> Result<u64> {
                let sql = format!(
                    "UPDATE subagent_notices \
                     SET state = 'consumed', reason = $4, \
                         dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
                         dispatch_worker_epoch = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE parent_session_id = $1 AND subagent_id = $2 \
                       AND turn_seq <= $3 AND state = 'enqueued'",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(parent_session_id)
                    .bind(subagent_id)
                    .bind(max_turn_seq)
                    .bind(reason)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected())
            }

            pub(super) async fn unsettled_subagent_notices_page(
                &self,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<SubagentNoticeRecord>> {
                let rows = if let Some((ts, cid)) = after {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM subagent_notices \
                         WHERE (state IN ('enqueued', 'accepted') \
                                OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL)) \
                           AND (created_at_ms > $1 OR (created_at_ms = $1 AND completion_id > $2)) \
                         ORDER BY created_at_ms ASC, completion_id ASC \
                         LIMIT $3"
                    );
                    sql::query_as::<_, NoticeRow>(&sql)
                        .bind(ts)
                        .bind(cid)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                } else {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM subagent_notices \
                         WHERE state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL) \
                         ORDER BY created_at_ms ASC, completion_id ASC \
                         LIMIT $1"
                    );
                    sql::query_as::<_, NoticeRow>(&sql)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                };
                rows.into_iter().map(NoticeRow::decode).collect()
            }

            pub(super) async fn non_terminal_or_unconfirmed_subagents(
                &self,
            ) -> Result<Vec<SubagentSessionRecord>> {
                let sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions \
                     WHERE state IN ('starting', 'running', 'stopping') \
                        OR (state IN ('killed', 'failed') AND cleanup_state <> 'confirmed') \
                     ORDER BY created_at_ms ASC, subagent_id ASC"
                );
                let rows = sql::query_as::<_, SessionRow>(&sql)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(SessionRow::decode).collect()
            }

            pub(super) async fn active_or_unconfirmed_subagents_for_account(
                &self,
                account_id: &str,
            ) -> Result<Vec<SubagentSessionRecord>> {
                let sql = format!(
                    "SELECT {SESSION_COLS} FROM subagent_sessions \
                     WHERE provider_account_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     ORDER BY created_at_ms ASC, subagent_id ASC"
                );
                let rows = sql::query_as::<_, SessionRow>(&sql)
                    .bind(account_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(SessionRow::decode).collect()
            }
        }
    };
}

subagent_queries_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "GREATEST",
    " FOR UPDATE",
    "deleted_at",
    lock_runtime_machine_cap_pg,
    check_account_active_pg,
    check_machine_child_caps_pg
);

subagent_queries_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "MAX",
    "",
    "deleted_at_ms",
    lock_runtime_machine_cap_sqlite,
    check_account_active_sqlite,
    check_machine_child_caps_sqlite
);
