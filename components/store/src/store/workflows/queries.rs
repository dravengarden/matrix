//! Shared PostgreSQL + SQLite query implementations for `workflows`,
//! `workflow_events`, and `workflow_notices`.

use crate::store::observed_sql as sql;
use crate::store::session_fence::HAS_LEFT;
use anyhow::Result;

use super::types::{
    AdmitWorkflow, AdmitWorkflowOutcome, MAX_CONCURRENT_WORKFLOWS_PER_MACHINE,
    MAX_CONCURRENT_WORKFLOWS_PER_SESSION, MAX_WORKFLOW_EVENT_BYTES, MAX_WORKFLOW_EVENTS,
    MAX_WORKFLOW_RECEIPTS, RecordWorkflowEvent, RecordWorkflowEventOutcome, SettleWorkflowTerminal,
    SettleWorkflowTerminalOutcome, WORKFLOW_ERROR_MAX_BYTES, WORKFLOW_EVENT_BODY_MAX_BYTES,
    WORKFLOW_NOTICE_TEXT_MAX_BYTES, WORKFLOW_OUTPUT_TAIL_MAX_BYTES, WorkflowAgentRecord,
    WorkflowAgentState, WorkflowAgentWorkspaceMode, WorkflowCleanupState, WorkflowEventKind,
    WorkflowEventRecord, WorkflowHandoffState, WorkflowNoticeRecord, WorkflowRecord,
    WorkflowRpcKind, WorkflowRpcReceiptRecord, WorkflowRpcState, WorkflowState,
    completion_id_for_workflow,
};
use crate::store::background_commands::sanitize_store_text;
use crate::store::child_capacity::{
    check_account_active_pg, check_account_active_sqlite, lock_target_workflow_cap_pg,
    lock_target_workflow_cap_sqlite,
};
use crate::store::sqlite::SqliteStorage;
use crate::store::{NoticeDeliveryState, PostgresStorage};

pub(super) const WORKFLOW_COLS: &str = "workflow_id, run_incarnation, parent_session_id, \
    owner_user_id, provider_account_id, runtime_machine_id, target_machine_id, operation_id, \
    args_hash, description, cwd, script_path, admitted_mode_rev, plan_fence_pending, \
    parent_cutoff_seq, trajectory_snapshot_json, definitions_json, clear_generation, \
    sync_wait_reserved, sync_wait_owner, sync_wait_lease_until_ms, handoff_state, \
    handoff_payload_json, state, cleanup_state, target_cleanup_confirmed, target_purged, \
    current_phase, exit_code, error_line, error_message, output_tail, output_total_bytes, \
    output_truncated, deadline_ms, created_at_ms, started_at_ms, finished_at_ms, updated_at_ms";

pub(super) const EVENT_COLS: &str = "workflow_id, seq, kind, phase_name, body, created_at_ms";

pub(super) const AGENT_COLS: &str = "agent_id, workflow_id, parent_session_id, session_id, \
    owner_user_id, provider_account_id, runtime_machine_id, target_machine_id, create_rpc_id, \
    phase_name, role, type_name, workspace_mode, workspace_path, branch_name, last_head_commit, \
    model, enable_write_tools, enable_mcp_tools, system_prompt, single_shot, state, \
    runtime_cleanup_confirmed, target_cleanup_confirmed, session_soft_deleted, cleanup_state, \
    turn_count, active_turn_seq, cancel_requested_turn_seq, active_turn_token, active_rpc_id, \
    active_schema_rev, active_schema_json, active_dispatch_command_id, \
    active_dispatch_worker_epoch, active_dispatch_floor_seq, active_prompt_echo_seq, \
    turn_finish_seq, turn_finish_json, \
    last_error, created_at_ms, updated_at_ms, closed_at_ms";

pub(super) const RECEIPT_COLS: &str = "workflow_id, rpc_id, kind, args_hash, state, \
    response_json, agent_id, created_at_ms, updated_at_ms";

pub(super) const NOTICE_COLS: &str = "completion_id, workflow_id, parent_session_id, \
    clear_generation, state, dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, \
    echo_seq, reason, last_undelivered_key, notice_text, created_at_ms, updated_at_ms";

#[derive(sqlx::FromRow)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct WorkflowRow {
    workflow_id: String,
    run_incarnation: String,
    parent_session_id: String,
    owner_user_id: String,
    provider_account_id: String,
    runtime_machine_id: String,
    target_machine_id: String,
    operation_id: String,
    args_hash: String,
    description: String,
    cwd: String,
    script_path: Option<String>,
    admitted_mode_rev: i64,
    plan_fence_pending: bool,
    parent_cutoff_seq: i64,
    trajectory_snapshot_json: String,
    definitions_json: String,
    clear_generation: i64,
    sync_wait_reserved: bool,
    sync_wait_owner: Option<String>,
    sync_wait_lease_until_ms: Option<i64>,
    handoff_state: String,
    handoff_payload_json: Option<String>,
    state: String,
    cleanup_state: String,
    target_cleanup_confirmed: bool,
    target_purged: bool,
    current_phase: Option<String>,
    exit_code: Option<i32>,
    error_line: Option<i32>,
    error_message: Option<String>,
    output_tail: String,
    output_total_bytes: i64,
    output_truncated: bool,
    deadline_ms: i64,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    updated_at_ms: i64,
}

impl WorkflowRow {
    pub(super) fn decode(self) -> Result<WorkflowRecord> {
        Ok(WorkflowRecord {
            workflow_id: self.workflow_id,
            run_incarnation: self.run_incarnation,
            parent_session_id: self.parent_session_id,
            owner_user_id: self.owner_user_id,
            provider_account_id: self.provider_account_id,
            runtime_machine_id: self.runtime_machine_id,
            target_machine_id: self.target_machine_id,
            operation_id: self.operation_id,
            args_hash: self.args_hash,
            description: self.description,
            cwd: self.cwd,
            script_path: self.script_path,
            admitted_mode_rev: self.admitted_mode_rev,
            plan_fence_pending: self.plan_fence_pending,
            parent_cutoff_seq: self.parent_cutoff_seq,
            trajectory_snapshot_json: self.trajectory_snapshot_json,
            definitions_json: self.definitions_json,
            clear_generation: self.clear_generation,
            sync_wait_reserved: self.sync_wait_reserved,
            sync_wait_owner: self.sync_wait_owner,
            sync_wait_lease_until_ms: self.sync_wait_lease_until_ms,
            handoff_state: WorkflowHandoffState::parse(&self.handoff_state)?,
            handoff_payload_json: self.handoff_payload_json,
            state: WorkflowState::parse(&self.state)?,
            cleanup_state: WorkflowCleanupState::parse(&self.cleanup_state)?,
            target_cleanup_confirmed: self.target_cleanup_confirmed,
            target_purged: self.target_purged,
            current_phase: self.current_phase,
            exit_code: self.exit_code,
            error_line: self.error_line,
            error_message: self.error_message,
            output_tail: self.output_tail,
            output_total_bytes: self.output_total_bytes,
            output_truncated: self.output_truncated,
            deadline_ms: self.deadline_ms,
            created_at_ms: self.created_at_ms,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct WorkflowEventRow {
    workflow_id: String,
    seq: i64,
    kind: String,
    phase_name: Option<String>,
    body: String,
    created_at_ms: i64,
}

impl WorkflowEventRow {
    pub(super) fn decode(self) -> Result<WorkflowEventRecord> {
        Ok(WorkflowEventRecord {
            workflow_id: self.workflow_id,
            seq: self.seq,
            kind: WorkflowEventKind::parse(&self.kind)?,
            phase_name: self.phase_name,
            body: self.body,
            created_at_ms: self.created_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct WorkflowAgentRow {
    agent_id: String,
    workflow_id: String,
    parent_session_id: String,
    session_id: String,
    owner_user_id: String,
    provider_account_id: String,
    runtime_machine_id: String,
    target_machine_id: String,
    create_rpc_id: String,
    phase_name: Option<String>,
    role: Option<String>,
    type_name: String,
    workspace_mode: String,
    workspace_path: String,
    branch_name: Option<String>,
    last_head_commit: Option<String>,
    model: String,
    enable_write_tools: bool,
    enable_mcp_tools: bool,
    system_prompt: Option<String>,
    single_shot: bool,
    state: String,
    runtime_cleanup_confirmed: bool,
    target_cleanup_confirmed: bool,
    session_soft_deleted: bool,
    cleanup_state: String,
    turn_count: i32,
    active_turn_seq: i32,
    cancel_requested_turn_seq: Option<i32>,
    active_turn_token: Option<String>,
    active_rpc_id: Option<String>,
    active_schema_rev: i32,
    active_schema_json: Option<String>,
    active_dispatch_command_id: Option<String>,
    active_dispatch_worker_epoch: Option<String>,
    active_dispatch_floor_seq: i64,
    active_prompt_echo_seq: Option<i64>,
    turn_finish_seq: Option<i32>,
    turn_finish_json: Option<String>,
    last_error: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    closed_at_ms: Option<i64>,
}

impl WorkflowAgentRow {
    pub(super) fn decode(self) -> Result<WorkflowAgentRecord> {
        Ok(WorkflowAgentRecord {
            agent_id: self.agent_id,
            workflow_id: self.workflow_id,
            parent_session_id: self.parent_session_id,
            session_id: self.session_id,
            owner_user_id: self.owner_user_id,
            provider_account_id: self.provider_account_id,
            runtime_machine_id: self.runtime_machine_id,
            target_machine_id: self.target_machine_id,
            create_rpc_id: self.create_rpc_id,
            phase_name: self.phase_name,
            role: self.role,
            type_name: self.type_name,
            workspace_mode: WorkflowAgentWorkspaceMode::parse(&self.workspace_mode)?,
            workspace_path: self.workspace_path,
            branch_name: self.branch_name,
            last_head_commit: self.last_head_commit,
            model: self.model,
            enable_write_tools: self.enable_write_tools,
            enable_mcp_tools: self.enable_mcp_tools,
            system_prompt: self.system_prompt,
            single_shot: self.single_shot,
            state: WorkflowAgentState::parse(&self.state)?,
            runtime_cleanup_confirmed: self.runtime_cleanup_confirmed,
            target_cleanup_confirmed: self.target_cleanup_confirmed,
            session_soft_deleted: self.session_soft_deleted,
            cleanup_state: WorkflowCleanupState::parse(&self.cleanup_state)?,
            turn_count: self.turn_count,
            active_turn_seq: self.active_turn_seq,
            cancel_requested_turn_seq: self.cancel_requested_turn_seq,
            active_turn_token: self.active_turn_token,
            active_rpc_id: self.active_rpc_id,
            active_schema_rev: self.active_schema_rev,
            active_schema_json: self.active_schema_json,
            active_dispatch_command_id: self.active_dispatch_command_id,
            active_dispatch_worker_epoch: self.active_dispatch_worker_epoch,
            active_dispatch_floor_seq: self.active_dispatch_floor_seq,
            active_prompt_echo_seq: self.active_prompt_echo_seq,
            turn_finish_seq: self.turn_finish_seq,
            turn_finish_json: self.turn_finish_json,
            last_error: self.last_error,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            closed_at_ms: self.closed_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct WorkflowRpcReceiptRow {
    workflow_id: String,
    rpc_id: String,
    kind: String,
    args_hash: String,
    state: String,
    response_json: Option<String>,
    agent_id: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl WorkflowRpcReceiptRow {
    pub(super) fn decode(self) -> Result<WorkflowRpcReceiptRecord> {
        Ok(WorkflowRpcReceiptRecord {
            workflow_id: self.workflow_id,
            rpc_id: self.rpc_id,
            kind: WorkflowRpcKind::parse(&self.kind)?,
            args_hash: self.args_hash,
            state: WorkflowRpcState::parse(&self.state)?,
            response_json: self.response_json,
            agent_id: self.agent_id,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct WorkflowNoticeRow {
    completion_id: String,
    workflow_id: String,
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

impl WorkflowNoticeRow {
    pub(super) fn decode(self) -> Result<WorkflowNoticeRecord> {
        Ok(WorkflowNoticeRecord {
            completion_id: self.completion_id,
            workflow_id: self.workflow_id,
            parent_session_id: self.parent_session_id,
            clear_generation: self.clear_generation,
            state: NoticeDeliveryState::parse(&self.state)?,
            dispatch_started_at_ms: self.dispatch_started_at_ms,
            dispatch_command_id: self.dispatch_command_id,
            dispatch_worker_epoch: self.dispatch_worker_epoch,
            echo_seq: self.echo_seq,
            reason: self.reason,
            last_undelivered_key: self.last_undelivered_key,
            notice_text: self.notice_text,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

macro_rules! workflow_queries_impl {
    (
        $backend:ty,
        $db:ty,
        $begin_tx:literal,
        $for_update:literal,
        $max_fn:literal,
        $deleted_col:literal,
        $lock_target_fn:path,
        $check_account_fn:path
    ) => {
        #[allow(clippy::too_many_lines)]
        impl $backend {
            pub(super) async fn admit_workflow(
                &self,
                req: AdmitWorkflow,
            ) -> Result<AdmitWorkflowOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::admit_workflow").await?;
                $lock_target_fn(&mut tx, &req.target_machine_id).await?;
                if !$check_account_fn(&mut tx, &req.owner_user_id, &req.provider_account_id).await?
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowOutcome::AccountStopped);
                }
                let parent_sql = format!(
                    "SELECT owner_user_id FROM sessions \
                     WHERE id = $1 AND trashed_at_ms IS NULL AND {} IS NULL{}",
                    $deleted_col, $for_update
                );
                let parent_owner: Option<(Option<String>,)> = sql::query_as(&parent_sql)
                    .bind(&req.parent_session_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let Some((owner,)) = parent_owner else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowOutcome::ParentMissingOrTrashed);
                };
                if owner.as_deref().unwrap_or("") != req.owner_user_id {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowOutcome::ParentMissingOrTrashed);
                }

                let replay_sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE parent_session_id = $1 AND operation_id = $2{}",
                    $for_update
                );
                if let Some(existing) = sql::query_as::<_, WorkflowRow>(&replay_sql)
                    .bind(&req.parent_session_id)
                    .bind(&req.operation_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let record = existing.decode()?;
                    sql::commit(tx).await?;
                    if record.args_hash == req.args_hash {
                        return Ok(AdmitWorkflowOutcome::IdempotentReplay(Box::new(record)));
                    }
                    return Ok(AdmitWorkflowOutcome::OperationConflict);
                }

                let left: bool = sql::query_scalar(HAS_LEFT)
                    .bind(&req.parent_session_id)
                    .fetch_one(&mut *tx)
                    .await?;
                if left {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowOutcome::ParentHasMoved);
                }

                let session_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflows \
                     WHERE parent_session_id = $1 \
                       AND (state IN ('starting', 'running', 'cancelling') \
                            OR cleanup_state <> 'confirmed')",
                )
                .bind(&req.parent_session_id)
                .fetch_one(&mut *tx)
                .await?;
                if session_active >= MAX_CONCURRENT_WORKFLOWS_PER_SESSION {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowOutcome::SessionConcurrencyLimit);
                }

                let machine_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflows \
                     WHERE target_machine_id = $1 \
                       AND (state IN ('starting', 'running', 'cancelling') \
                            OR cleanup_state <> 'confirmed')",
                )
                .bind(&req.target_machine_id)
                .fetch_one(&mut *tx)
                .await?;
                if machine_active >= MAX_CONCURRENT_WORKFLOWS_PER_MACHINE {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowOutcome::MachineConcurrencyLimit);
                }

                let description = sanitize_store_text(&req.description, 512);
                let cwd = sanitize_store_text(&req.cwd, 4096);
                let script_path = req
                    .script_path
                    .as_deref()
                    .map(|p| sanitize_store_text(p, 4096));
                let insert_sql = format!(
                    "INSERT INTO workflows \
                     (workflow_id, run_incarnation, parent_session_id, owner_user_id, \
                      provider_account_id, runtime_machine_id, target_machine_id, operation_id, \
                      args_hash, description, cwd, script_path, admitted_mode_rev, \
                      plan_fence_pending, parent_cutoff_seq, trajectory_snapshot_json, \
                      definitions_json, clear_generation, sync_wait_reserved, sync_wait_owner, \
                      sync_wait_lease_until_ms, state, cleanup_state, target_cleanup_confirmed, \
                      output_tail, output_total_bytes, output_truncated, deadline_ms, \
                      created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
                             FALSE, $14, $15, $16, 0, $17, $18, $19, 'starting', 'unconfirmed', \
                             FALSE, '', 0, FALSE, $20, $21, $21) \
                     RETURNING {WORKFLOW_COLS}"
                );
                let row: WorkflowRow = sql::query_as(&insert_sql)
                    .bind(&req.workflow_id)
                    .bind(&req.run_incarnation)
                    .bind(&req.parent_session_id)
                    .bind(&req.owner_user_id)
                    .bind(&req.provider_account_id)
                    .bind(&req.runtime_machine_id)
                    .bind(&req.target_machine_id)
                    .bind(&req.operation_id)
                    .bind(&req.args_hash)
                    .bind(&description)
                    .bind(&cwd)
                    .bind(script_path.as_deref())
                    .bind(req.admitted_mode_rev)
                    .bind(req.parent_cutoff_seq)
                    .bind(&req.trajectory_snapshot_json)
                    .bind(&req.definitions_json)
                    .bind(req.sync_wait_reserved)
                    .bind(req.sync_wait_owner.as_deref())
                    .bind(req.sync_wait_lease_until_ms)
                    .bind(req.deadline_ms)
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(AdmitWorkflowOutcome::Admitted(Box::new(row.decode()?)))
            }

            pub(super) async fn mark_workflow_running(
                &self,
                workflow_id: &str,
                run_incarnation: &str,
                now_ms: i64,
            ) -> Result<Option<WorkflowRecord>> {
                let sql = format!(
                    "UPDATE workflows \
                     SET state = 'running', \
                         started_at_ms = COALESCE(started_at_ms, $3), \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1 AND run_incarnation = $2 AND state = 'starting' \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let row: Option<WorkflowRow> = sql::query_as(&sql)
                    .bind(workflow_id)
                    .bind(run_incarnation)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowRow::decode).transpose()
            }

            pub(super) async fn record_workflow_event(
                &self,
                req: RecordWorkflowEvent,
            ) -> Result<RecordWorkflowEventOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::record_workflow_event").await?;
                let wf_sql = format!(
                    "SELECT state FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_state: Option<String> = sql::query_scalar(&wf_sql)
                    .bind(&req.workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if wf_state.as_deref() != Some("running") && wf_state.as_deref() != Some("starting")
                {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowEventOutcome::WorkflowNotRunning);
                }

                let rcpt_sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2{}",
                    $for_update
                );
                if let Some(existing) = sql::query_as::<_, WorkflowRpcReceiptRow>(&rcpt_sql)
                    .bind(&req.workflow_id)
                    .bind(&req.rpc_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let receipt = existing.decode()?;
                    sql::commit(tx).await?;
                    if receipt.state == WorkflowRpcState::Cancelled {
                        return Ok(RecordWorkflowEventOutcome::Cancelled);
                    }
                    if receipt.args_hash != req.args_hash {
                        return Ok(RecordWorkflowEventOutcome::Conflict);
                    }
                    return Ok(RecordWorkflowEventOutcome::Replay(receipt));
                }

                let (ev_count, ev_bytes): (i64, i64) = sql::query_as(
                    "SELECT COUNT(*), COALESCE(SUM(LENGTH(body)), 0) \
                     FROM workflow_events WHERE workflow_id = $1",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                let rcpt_count: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_rpc_receipts WHERE workflow_id = $1",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                let body = sanitize_store_text(&req.body, WORKFLOW_EVENT_BODY_MAX_BYTES);
                if ev_count >= MAX_WORKFLOW_EVENTS
                    || ev_bytes.saturating_add(i64::try_from(body.len()).unwrap_or(i64::MAX))
                        > MAX_WORKFLOW_EVENT_BYTES
                    || rcpt_count >= MAX_WORKFLOW_RECEIPTS
                {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowEventOutcome::BudgetExceeded);
                }

                let next_seq: i64 = sql::query_scalar(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM workflow_events WHERE workflow_id = $1",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                let phase_name = req
                    .phase_name
                    .as_deref()
                    .map(|p| sanitize_store_text(p, 256));
                let response_json = serde_json::json!({ "seq": next_seq }).to_string();
                let rpc_kind = match req.kind {
                    WorkflowEventKind::Log => WorkflowRpcKind::Log,
                    WorkflowEventKind::Phase => WorkflowRpcKind::Phase,
                };
                sql::query(
                    "INSERT INTO workflow_rpc_receipts \
                     (workflow_id, rpc_id, kind, args_hash, state, response_json, agent_id, \
                      created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, 'completed', $5, NULL, $6, $6)",
                )
                .bind(&req.workflow_id)
                .bind(&req.rpc_id)
                .bind(rpc_kind.code())
                .bind(&req.args_hash)
                .bind(&response_json)
                .bind(req.now_ms)
                .execute(&mut *tx)
                .await?;

                let ev_sql = format!(
                    "INSERT INTO workflow_events \
                     (workflow_id, seq, kind, phase_name, body, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6) \
                     RETURNING {EVENT_COLS}"
                );
                let event: WorkflowEventRow = sql::query_as(&ev_sql)
                    .bind(&req.workflow_id)
                    .bind(next_seq)
                    .bind(req.kind.code())
                    .bind(phase_name.as_deref())
                    .bind(&body)
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;

                if req.kind == WorkflowEventKind::Phase {
                    let upd = format!(
                        "UPDATE workflows \
                         SET current_phase = $2, updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE workflow_id = $1",
                        $max_fn
                    );
                    sql::query(&upd)
                        .bind(&req.workflow_id)
                        .bind(phase_name.as_deref().unwrap_or(body.as_str()))
                        .bind(req.now_ms)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
                Ok(RecordWorkflowEventOutcome::Recorded(event.decode()?))
            }

            async fn lock_parent_and_workflow_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                workflow_id: &str,
            ) -> Result<Option<(bool, WorkflowRecord)>> {
                // Lock parent session BEFORE workflows to match Clear's lock order
                // (`sessions -> workflows -> workflow_agents -> workflow_notices`).
                let parent_id: Option<String> = sql::query_scalar(
                    "SELECT parent_session_id FROM workflows WHERE workflow_id = $1",
                )
                .bind(workflow_id)
                .fetch_optional(&mut **tx)
                .await?;
                let Some(parent_id) = parent_id else {
                    return Ok(None);
                };
                let sess_sql = format!(
                    "SELECT ({} IS NOT NULL) FROM sessions WHERE id = $1{}",
                    $deleted_col, $for_update
                );
                let parent_deleted: Option<bool> = sql::query_scalar(&sess_sql)
                    .bind(&parent_id)
                    .fetch_optional(&mut **tx)
                    .await?;
                let wf_sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let Some(wf_row) = sql::query_as::<_, WorkflowRow>(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut **tx)
                    .await?
                else {
                    return Ok(None);
                };
                Ok(Some((parent_deleted.unwrap_or(true), wf_row.decode()?)))
            }

            pub(super) async fn settle_workflow_terminal(
                &self,
                req: SettleWorkflowTerminal,
            ) -> Result<Option<SettleWorkflowTerminalOutcome>> {
                anyhow::ensure!(
                    req.terminal_state.is_terminal(),
                    "settle_workflow_terminal requires a terminal state"
                );
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::settle_workflow_terminal").await?;
                let Some((parent_missing_or_trashed, existing)) =
                    Self::lock_parent_and_workflow_tx(&mut tx, &req.workflow_id).await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                if existing.state.is_terminal() {
                    if req.target_cleanup_confirmed && !existing.target_cleanup_confirmed {
                        Self::confirm_terminal_target_cleanup_tx(
                            &mut tx,
                            &req.workflow_id,
                            req.now_ms,
                        )
                        .await?;
                    }
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                let stop_agents_sql = format!(
                    "UPDATE workflow_agents \
                     SET state = 'stopping', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE workflow_id = $1 \
                       AND state IN ('starting', 'running', 'waiting') \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let stopped_rows: Vec<WorkflowAgentRow> = sql::query_as(&stop_agents_sql)
                    .bind(&req.workflow_id)
                    .bind(req.now_ms)
                    .fetch_all(&mut *tx)
                    .await?;
                let stopped_agents = stopped_rows
                    .into_iter()
                    .map(WorkflowAgentRow::decode)
                    .collect::<Result<Vec<_>>>()?;

                let unconfirmed_agents: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
                     WHERE workflow_id = $1 AND cleanup_state <> 'confirmed'",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                let target_confirmed =
                    existing.target_cleanup_confirmed || req.target_cleanup_confirmed;
                let cleanup_state = if target_confirmed && unconfirmed_agents == 0 {
                    "confirmed"
                } else {
                    "unconfirmed"
                };

                // Decide notice suppression strictly under the sessions + workflow locks:
                // any Clear (`clear_generation > 0`) or Trash/deletion suppresses notices.
                let effective_suppress =
                    req.suppress_notice || existing.clear_generation > 0 || parent_missing_or_trashed;
                let use_pending_sync = !effective_suppress
                    && existing.sync_wait_reserved
                    && existing.sync_wait_owner.as_deref() == Some(req.current_boot_id.as_str())
                    && existing
                        .sync_wait_lease_until_ms
                        .is_some_and(|lease| lease > req.now_ms);
                let keep_sync_reserved = use_pending_sync;
                let handoff_state = if effective_suppress {
                    "suppressed"
                } else if use_pending_sync {
                    "pending"
                } else {
                    "async_enqueued"
                };

                let error_message = req
                    .error_message
                    .as_deref()
                    .map(|m| sanitize_store_text(m, WORKFLOW_ERROR_MAX_BYTES));
                let output_tail =
                    sanitize_store_text(&req.output_tail, WORKFLOW_OUTPUT_TAIL_MAX_BYTES);
                let upd_wf = format!(
                    "UPDATE workflows \
                     SET state = $2, \
                         cleanup_state = $3, \
                         target_cleanup_confirmed = $4, \
                         sync_wait_reserved = $5, \
                         handoff_state = $6, \
                         exit_code = $7, \
                         error_line = $8, \
                         error_message = $9, \
                         output_tail = $10, \
                         output_total_bytes = $11, \
                         output_truncated = $12, \
                         finished_at_ms = COALESCE(finished_at_ms, $13), \
                         updated_at_ms = {}(updated_at_ms + 1, $13) \
                     WHERE workflow_id = $1 \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let updated_wf: WorkflowRow = sql::query_as(&upd_wf)
                    .bind(&req.workflow_id)
                    .bind(req.terminal_state.code())
                    .bind(cleanup_state)
                    .bind(target_confirmed)
                    .bind(keep_sync_reserved)
                    .bind(handoff_state)
                    .bind(req.exit_code)
                    .bind(req.error_line)
                    .bind(error_message.as_deref())
                    .bind(&output_tail)
                    .bind(req.output_total_bytes)
                    .bind(req.output_truncated)
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                let workflow = updated_wf.decode()?;

                let notice = if effective_suppress {
                    None
                } else {
                    Self::insert_terminal_notice_tx(&mut tx, &workflow, &req, use_pending_sync)
                        .await?
                };
                sql::commit(tx).await?;
                Ok(Some(SettleWorkflowTerminalOutcome {
                    workflow,
                    notice,
                    stopped_agents,
                }))
            }

            async fn confirm_terminal_target_cleanup_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                workflow_id: &str,
                now_ms: i64,
            ) -> Result<()> {
                let unconfirmed_agents: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
                     WHERE workflow_id = $1 AND cleanup_state <> 'confirmed'",
                )
                .bind(workflow_id)
                .fetch_one(&mut **tx)
                .await?;
                let cleanup = if unconfirmed_agents == 0 {
                    "confirmed"
                } else {
                    "unconfirmed"
                };
                let upd = format!(
                    "UPDATE workflows \
                     SET target_cleanup_confirmed = TRUE, cleanup_state = $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1",
                    $max_fn
                );
                sql::query(&upd)
                    .bind(workflow_id)
                    .bind(cleanup)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                Ok(())
            }

            async fn insert_terminal_notice_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                workflow: &WorkflowRecord,
                req: &SettleWorkflowTerminal,
                use_pending_sync: bool,
            ) -> Result<Option<WorkflowNoticeRecord>> {
                let completion_id = completion_id_for_workflow(&req.workflow_id);
                let notice_state = if use_pending_sync {
                    "pending_sync"
                } else {
                    "enqueued"
                };
                let notice_text =
                    sanitize_store_text(&req.notice_text, WORKFLOW_NOTICE_TEXT_MAX_BYTES);
                let ins_notice = format!(
                    "INSERT INTO workflow_notices \
                     (completion_id, workflow_id, parent_session_id, clear_generation, state, \
                      notice_text, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $7) \
                     ON CONFLICT (workflow_id) DO NOTHING \
                     RETURNING {NOTICE_COLS}"
                );
                sql::query_as::<_, WorkflowNoticeRow>(&ins_notice)
                    .bind(&completion_id)
                    .bind(&req.workflow_id)
                    .bind(&workflow.parent_session_id)
                    .bind(workflow.clear_generation)
                    .bind(notice_state)
                    .bind(&notice_text)
                    .bind(req.now_ms)
                    .fetch_optional(&mut **tx)
                    .await?
                    .map(WorkflowNoticeRow::decode)
                    .transpose()
            }

            pub(super) async fn try_consume_sync_wait_notice(
                &self,
                workflow_id: &str,
                owner_boot_id: &str,
                handoff_payload_json: &str,
                now_ms: i64,
            ) -> Result<Option<WorkflowRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::try_consume_sync_wait_notice").await?;
                let wf_sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let Some(wf_row) = sql::query_as::<_, WorkflowRow>(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let wf = wf_row.decode()?;
                if wf.sync_wait_owner.as_deref() != Some(owner_boot_id)
                    || wf.clear_generation > 0
                {
                    sql::commit(tx).await?;
                    return Ok(None);
                }
                let consume_sql = format!(
                    "UPDATE workflow_notices \
                     SET state = 'consumed', reason = 'returned_synchronously', \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE workflow_id = $1 AND state = 'pending_sync'",
                    $max_fn
                );
                let res = sql::query(&consume_sql)
                    .bind(workflow_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                if res.rows_affected() != 1 {
                    sql::commit(tx).await?;
                    return Ok(None);
                }
                let clear_wf = format!(
                    "UPDATE workflows \
                     SET sync_wait_reserved = FALSE, sync_wait_owner = NULL, \
                         sync_wait_lease_until_ms = NULL, \
                         handoff_state = 'sync_returned', \
                         handoff_payload_json = $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1 \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let updated: WorkflowRow = sql::query_as(&clear_wf)
                    .bind(workflow_id)
                    .bind(handoff_payload_json)
                    .bind(now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(Some(updated.decode()?))
            }

            pub(super) async fn release_sync_wait_and_enqueue(
                &self,
                workflow_id: &str,
                owner_boot_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::release_sync_wait_and_enqueue").await?;
                let promote_sql = format!(
                    "UPDATE workflow_notices \
                     SET state = 'enqueued', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE workflow_id = $1 AND state = 'pending_sync'",
                    $max_fn
                );
                let promoted = sql::query(&promote_sql)
                    .bind(workflow_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                let did_promote = promoted.rows_affected() == 1;
                let clear_wf = format!(
                    "UPDATE workflows \
                     SET sync_wait_reserved = FALSE, sync_wait_owner = NULL, \
                         sync_wait_lease_until_ms = NULL, \
                         handoff_state = CASE WHEN $4 THEN 'async_enqueued' ELSE handoff_state END, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1 \
                       AND (sync_wait_owner IS NULL OR sync_wait_owner = $2)",
                    $max_fn
                );
                sql::query(&clear_wf)
                    .bind(workflow_id)
                    .bind(owner_boot_id)
                    .bind(now_ms)
                    .bind(did_promote)
                    .execute(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(did_promote)
            }

            pub(super) async fn promote_orphaned_pending_sync_notices(
                &self,
                current_boot_id: &str,
                now_ms: i64,
            ) -> Result<Vec<WorkflowNoticeRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::promote_orphaned_pending_sync_notices").await?;
                let wf_ids: Vec<String> = sql::query_scalar(
                    "SELECT n.workflow_id \
                     FROM workflow_notices AS n \
                     JOIN workflows AS w ON w.workflow_id = n.workflow_id \
                     WHERE n.state = 'pending_sync' \
                       AND NOT (w.sync_wait_reserved = TRUE \
                                AND w.sync_wait_owner = $1 \
                                AND w.sync_wait_lease_until_ms > $2) \
                     ORDER BY n.workflow_id ASC",
                )
                .bind(current_boot_id)
                .bind(now_ms)
                .fetch_all(&mut *tx)
                .await?;
                let mut promoted = Vec::new();
                for wf_id in wf_ids {
                    let clear_wf = format!(
                        "UPDATE workflows \
                         SET sync_wait_reserved = FALSE, sync_wait_owner = NULL, \
                             sync_wait_lease_until_ms = NULL, \
                             handoff_state = 'async_enqueued', \
                             updated_at_ms = {}(updated_at_ms + 1, $2) \
                         WHERE workflow_id = $1 \
                           AND NOT (sync_wait_reserved = TRUE \
                                    AND sync_wait_owner = $3 \
                                    AND sync_wait_lease_until_ms > $2)",
                        $max_fn
                    );
                    sql::query(&clear_wf)
                        .bind(&wf_id)
                        .bind(now_ms)
                        .bind(current_boot_id)
                        .execute(&mut *tx)
                        .await?;
                    let upd_notice = format!(
                        "UPDATE workflow_notices \
                         SET state = 'enqueued', updated_at_ms = {}(updated_at_ms + 1, $2) \
                         WHERE workflow_id = $1 AND state = 'pending_sync' \
                         RETURNING {NOTICE_COLS}",
                        $max_fn
                    );
                    if let Some(row) = sql::query_as::<_, WorkflowNoticeRow>(&upd_notice)
                        .bind(&wf_id)
                        .bind(now_ms)
                        .fetch_optional(&mut *tx)
                        .await?
                    {
                        promoted.push(row.decode()?);
                    }
                }
                sql::commit(tx).await?;
                Ok(promoted)
            }

            pub(super) async fn mark_workflow_cancelling(
                &self,
                workflow_id: &str,
                set_plan_fence: bool,
                now_ms: i64,
            ) -> Result<Option<WorkflowRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::mark_workflow_cancelling").await?;
                let wf_sql = format!(
                    "UPDATE workflows \
                     SET state = CASE WHEN state IN ('starting', 'running') THEN 'cancelling' ELSE state END, \
                         plan_fence_pending = plan_fence_pending OR $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1 \
                       AND state IN ('starting', 'running', 'cancelling') \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let row: Option<WorkflowRow> = sql::query_as(&wf_sql)
                    .bind(workflow_id)
                    .bind(set_plan_fence)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?;
                if row.is_some() {
                    let stop_agents = format!(
                        "UPDATE workflow_agents \
                         SET state = 'stopping', updated_at_ms = {}(updated_at_ms + 1, $2) \
                         WHERE workflow_id = $1 \
                           AND state IN ('starting', 'running', 'waiting')",
                        $max_fn
                    );
                    sql::query(&stop_agents)
                        .bind(workflow_id)
                        .bind(now_ms)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
                row.map(WorkflowRow::decode).transpose()
            }

            pub(super) async fn mark_workflows_cancelling_for_parent(
                &self,
                parent_session_id: &str,
                set_plan_fence: bool,
                now_ms: i64,
            ) -> Result<Vec<WorkflowRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::mark_workflows_cancelling_for_parent").await?;
                let wf_sql = format!(
                    "UPDATE workflows \
                     SET state = CASE WHEN state IN ('starting', 'running') THEN 'cancelling' ELSE state END, \
                         plan_fence_pending = plan_fence_pending OR $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 \
                       AND state IN ('starting', 'running', 'cancelling') \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let rows: Vec<WorkflowRow> = sql::query_as(&wf_sql)
                    .bind(parent_session_id)
                    .bind(set_plan_fence)
                    .bind(now_ms)
                    .fetch_all(&mut *tx)
                    .await?;
                let stop_agents = format!(
                    "UPDATE workflow_agents \
                     SET state = 'stopping', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE parent_session_id = $1 \
                       AND state IN ('starting', 'running', 'waiting')",
                    $max_fn
                );
                sql::query(&stop_agents)
                    .bind(parent_session_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                rows.into_iter().map(WorkflowRow::decode).collect()
            }

            pub(super) async fn mark_workflows_cancelling_for_account(
                &self,
                account_id: &str,
                now_ms: i64,
            ) -> Result<Vec<WorkflowRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::mark_workflows_cancelling_for_account").await?;
                let wf_sql = format!(
                    "UPDATE workflows \
                     SET state = CASE WHEN state IN ('starting', 'running') THEN 'cancelling' ELSE state END, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE provider_account_id = $1 \
                       AND state IN ('starting', 'running', 'cancelling') \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let rows: Vec<WorkflowRow> = sql::query_as(&wf_sql)
                    .bind(account_id)
                    .bind(now_ms)
                    .fetch_all(&mut *tx)
                    .await?;
                let stop_agents = format!(
                    "UPDATE workflow_agents \
                     SET state = 'stopping', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE provider_account_id = $1 \
                       AND state IN ('starting', 'running', 'waiting')",
                    $max_fn
                );
                sql::query(&stop_agents)
                    .bind(account_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                rows.into_iter().map(WorkflowRow::decode).collect()
            }

            pub(super) async fn mark_workflow_target_cleanup_confirmed(
                &self,
                workflow_id: &str,
                now_ms: i64,
            ) -> Result<Option<WorkflowRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::mark_workflow_target_cleanup_confirmed").await?;
                let wf_sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let Some(existing) = sql::query_as::<_, WorkflowRow>(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let existing = existing.decode()?;
                let unconfirmed_agents: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
                     WHERE workflow_id = $1 AND cleanup_state <> 'confirmed'",
                )
                .bind(workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                let cleanup = if existing.state.is_terminal() && unconfirmed_agents == 0 {
                    "confirmed"
                } else {
                    "unconfirmed"
                };
                let upd = format!(
                    "UPDATE workflows \
                     SET target_cleanup_confirmed = TRUE, cleanup_state = $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1 \
                     RETURNING {WORKFLOW_COLS}",
                    $max_fn
                );
                let row: WorkflowRow = sql::query_as(&upd)
                    .bind(workflow_id)
                    .bind(cleanup)
                    .bind(now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(Some(row.decode()?))
            }

            pub(super) async fn get_workflow(
                &self,
                parent_session_id: &str,
                workflow_id: &str,
            ) -> Result<Option<WorkflowRecord>> {
                let sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE parent_session_id = $1 AND workflow_id = $2"
                );
                let row: Option<WorkflowRow> = sql::query_as(&sql)
                    .bind(parent_session_id)
                    .bind(workflow_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowRow::decode).transpose()
            }

            pub(super) async fn get_workflow_by_id(
                &self,
                workflow_id: &str,
            ) -> Result<Option<WorkflowRecord>> {
                let sql = format!("SELECT {WORKFLOW_COLS} FROM workflows WHERE workflow_id = $1");
                let row: Option<WorkflowRow> = sql::query_as(&sql)
                    .bind(workflow_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowRow::decode).transpose()
            }

            pub(super) async fn get_workflow_by_operation(
                &self,
                parent_session_id: &str,
                operation_id: &str,
            ) -> Result<Option<WorkflowRecord>> {
                let sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE parent_session_id = $1 AND operation_id = $2"
                );
                let row: Option<WorkflowRow> = sql::query_as(&sql)
                    .bind(parent_session_id)
                    .bind(operation_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowRow::decode).transpose()
            }

            pub(super) async fn list_workflows(
                &self,
                parent_session_id: &str,
            ) -> Result<Vec<WorkflowRecord>> {
                let sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE parent_session_id = $1 \
                     ORDER BY created_at_ms DESC, workflow_id DESC"
                );
                let rows: Vec<WorkflowRow> = sql::query_as(&sql)
                    .bind(parent_session_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(WorkflowRow::decode).collect()
            }

            pub(super) async fn list_workflow_events(
                &self,
                workflow_id: &str,
                limit: i64,
            ) -> Result<Vec<WorkflowEventRecord>> {
                let sql = format!(
                    "SELECT {EVENT_COLS} FROM workflow_events \
                     WHERE workflow_id = $1 \
                     ORDER BY seq ASC LIMIT $2"
                );
                let rows: Vec<WorkflowEventRow> = sql::query_as(&sql)
                    .bind(workflow_id)
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(WorkflowEventRow::decode).collect()
            }

            pub(super) async fn list_workflow_agents(
                &self,
                workflow_id: &str,
            ) -> Result<Vec<WorkflowAgentRecord>> {
                let sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE workflow_id = $1 \
                     ORDER BY created_at_ms ASC, agent_id ASC"
                );
                let rows: Vec<WorkflowAgentRow> = sql::query_as(&sql)
                    .bind(workflow_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(WorkflowAgentRow::decode).collect()
            }

            pub(super) async fn non_terminal_or_unconfirmed_workflows(
                &self,
            ) -> Result<Vec<WorkflowRecord>> {
                let sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE state IN ('starting', 'running', 'cancelling') \
                        OR cleanup_state <> 'confirmed' \
                     ORDER BY updated_at_ms ASC, workflow_id ASC"
                );
                let rows: Vec<WorkflowRow> = sql::query_as(&sql).fetch_all(&self.pool).await?;
                rows.into_iter().map(WorkflowRow::decode).collect()
            }

            pub(super) async fn active_or_unconfirmed_workflows_for_account(
                &self,
                account_id: &str,
            ) -> Result<Vec<WorkflowRecord>> {
                let sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE provider_account_id = $1 \
                       AND (state IN ('starting', 'running', 'cancelling') \
                            OR cleanup_state <> 'confirmed') \
                     ORDER BY created_at_ms ASC, workflow_id ASC"
                );
                let rows: Vec<WorkflowRow> = sql::query_as(&sql)
                    .bind(account_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(WorkflowRow::decode).collect()
            }

            pub(super) async fn workflow_notice(
                &self,
                parent_session_id: &str,
                completion_id: &str,
            ) -> Result<Option<WorkflowNoticeRecord>> {
                let sql = format!(
                    "SELECT {NOTICE_COLS} FROM workflow_notices \
                     WHERE parent_session_id = $1 AND completion_id = $2"
                );
                let row: Option<WorkflowNoticeRow> = sql::query_as(&sql)
                    .bind(parent_session_id)
                    .bind(completion_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowNoticeRow::decode).transpose()
            }

            pub(super) async fn unsettled_workflow_notices_page(
                &self,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<WorkflowNoticeRecord>> {
                let rows: Vec<WorkflowNoticeRow> = if let Some((after_ms, after_id)) = after {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM workflow_notices \
                         WHERE (state IN ('enqueued', 'accepted') \
                                OR (state = 'unknown' \
                                    AND reason IN ('worker_stopped', 'turn_unconfirmed') \
                                    AND echo_seq IS NOT NULL)) \
                           AND (created_at_ms > $1 \
                                OR (created_at_ms = $1 AND completion_id > $2)) \
                         ORDER BY created_at_ms ASC, completion_id ASC \
                         LIMIT $3"
                    );
                    sql::query_as(&sql)
                        .bind(after_ms)
                        .bind(after_id)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                } else {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM workflow_notices \
                         WHERE (state IN ('enqueued', 'accepted') \
                                OR (state = 'unknown' \
                                    AND reason IN ('worker_stopped', 'turn_unconfirmed') \
                                    AND echo_seq IS NOT NULL)) \
                         ORDER BY created_at_ms ASC, completion_id ASC \
                         LIMIT $1"
                    );
                    sql::query_as(&sql).bind(limit).fetch_all(&self.pool).await?
                };
                rows.into_iter().map(WorkflowNoticeRow::decode).collect()
            }

            pub(super) async fn mark_workflow_target_purged(
                &self,
                workflow_id: &str,
                now_ms: i64,
            ) -> Result<()> {
                let sql = format!(
                    "UPDATE workflows \
                     SET target_purged = TRUE, updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE workflow_id = $1",
                    $max_fn
                );
                sql::query(&sql)
                    .bind(workflow_id)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(())
            }

            pub(super) async fn list_workflows_pending_target_purge(
                &self,
                limit: i64,
            ) -> Result<Vec<WorkflowRecord>> {
                let sql = format!(
                    "SELECT {WORKFLOW_COLS} FROM workflows \
                     WHERE state IN ('completed', 'failed', 'expired', 'stopped', 'interrupted') \
                       AND cleanup_state = 'confirmed' \
                       AND target_purged = FALSE \
                     ORDER BY finished_at_ms ASC, workflow_id ASC \
                     LIMIT $1"
                );
                let rows: Vec<WorkflowRow> = sql::query_as(&sql)
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(WorkflowRow::decode).collect()
            }
        }
    };
}

workflow_queries_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "GREATEST",
    "deleted_at",
    lock_target_workflow_cap_pg,
    check_account_active_pg
);

workflow_queries_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "MAX",
    "deleted_at_ms",
    lock_target_workflow_cap_sqlite,
    check_account_active_sqlite
);

/// What moves to the ledger.
impl SqliteStorage {
    pub(super) async fn all_workflows(&self) -> Result<Vec<WorkflowRecord>> {
        let sql = format!("SELECT {WORKFLOW_COLS} FROM workflows ORDER BY workflow_id");
        let rows: Vec<WorkflowRow> = sql::query_as(&sql).fetch_all(&self.pool).await?;
        rows.into_iter().map(WorkflowRow::decode).collect()
    }

    pub(super) async fn workflow_rpc_receipts(
        &self,
        workflow_id: &str,
    ) -> Result<Vec<WorkflowRpcReceiptRecord>> {
        let sql =
            format!("SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts WHERE workflow_id = $1");
        let rows: Vec<WorkflowRpcReceiptRow> = sql::query_as(&sql)
            .bind(workflow_id)
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(WorkflowRpcReceiptRow::decode)
            .collect()
    }

    /// How often the conversation of a session was cleared.
    pub(super) async fn clears_of(&self, session: &str) -> Result<u64> {
        let query = "SELECT generation FROM session_widget_clears WHERE session_id = $1";
        let clears: Option<i64> = sql::query_scalar(query)
            .bind(session)
            .fetch_optional(&self.pool)
            .await?;
        Ok(u64::try_from(clears.unwrap_or(0))?)
    }

    /// The state and the text of its one notice.
    pub(super) async fn notice_of_workflow(
        &self,
        workflow_id: &str,
    ) -> Result<Option<(NoticeDeliveryState, String)>> {
        let sql = format!("SELECT {NOTICE_COLS} FROM workflow_notices WHERE workflow_id = $1");
        let row: Option<WorkflowNoticeRow> = sql::query_as(&sql)
            .bind(workflow_id)
            .fetch_optional(&self.pool)
            .await?;
        let notice = row.map(WorkflowNoticeRow::decode).transpose()?;
        Ok(notice.map(|notice| (notice.state, notice.notice_text)))
    }
}
