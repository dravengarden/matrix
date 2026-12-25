//! Shared PostgreSQL + SQLite query implementations for `workflow_agents` and
//! `workflow_rpc_receipts`, enforcing the Stage 4 total lock order
//! (`lock_runtime_machine_cap` -> `check_account_active` -> `workflows` ->
//! `workflow_rpc_receipts` -> `workflow_agents`).

use crate::store::observed_sql as sql;
use anyhow::Result;

use super::queries::{AGENT_COLS, RECEIPT_COLS, WorkflowAgentRow, WorkflowRpcReceiptRow};
use super::types::{
    AdmitWorkflowAgentOutcome, AdmitWorkflowAgentRun, AdmitWorkflowAgentTurn,
    CancelWorkflowRpcOutcome, MAX_ACTIVE_TURNS_PER_WORKFLOW, MAX_RETAINED_HANDLES_PER_WORKFLOW,
    MAX_TOTAL_AGENTS_PER_WORKFLOW, MAX_TURNS_PER_WORKFLOW_AGENT, MAX_WORKFLOW_RECEIPTS,
    RecordWorkflowAgentFinish, RecordWorkflowAgentFinishOutcome, RpcReserveOutcome,
    SettleWorkflowAgentTurnEnd, SettleWorkflowAgentTurnEndOutcome, WORKFLOW_ERROR_MAX_BYTES,
    WORKFLOW_FINISH_JSON_MAX_BYTES, WORKFLOW_RPC_RESPONSE_MAX_BYTES, WorkflowAgentCleanupOutcome,
    WorkflowAgentCloseOutcome, WorkflowAgentRecord, WorkflowAgentState, WorkflowRpcKind,
    WorkflowRpcReceiptRecord, WorkflowRpcState, WorkflowState,
};
use crate::store::PostgresStorage;
use crate::store::background_commands::sanitize_store_text;
use crate::store::child_capacity::{
    MachineChildCapRejection, check_account_active_pg, check_account_active_sqlite,
    check_machine_child_caps_pg, check_machine_child_caps_sqlite, has_progressing_children_pg,
    has_progressing_children_sqlite, lock_runtime_machine_cap_pg, lock_runtime_machine_cap_sqlite,
};
use crate::store::sqlite::SqliteStorage;

fn build_turn_ok_response_json(
    agent: &WorkflowAgentRecord,
    result_value: &serde_json::Value,
) -> Result<String, &'static str> {
    let payload = serde_json::json!({
        "agent_id": agent.agent_id,
        "result": result_value,
        "branch_name": agent.branch_name,
        "head_commit": agent.last_head_commit,
    });
    let serialized =
        serde_json::to_string(&payload).map_err(|_| "response_serialization_failed")?;
    if serialized.len() > WORKFLOW_RPC_RESPONSE_MAX_BYTES {
        return Err("response_exceeds_max_bytes");
    }
    Ok(serialized)
}

pub(super) fn build_turn_error_response_json(code: &str, message: &str) -> String {
    serde_json::json!({
        "code": code,
        "message": sanitize_store_text(message, WORKFLOW_ERROR_MAX_BYTES),
    })
    .to_string()
}

pub(super) fn classify_turn_end_outcome(
    agent: &WorkflowAgentRecord,
    turn_cancelled: bool,
    req: &SettleWorkflowAgentTurnEnd,
) -> (WorkflowRpcState, Option<String>, Option<String>) {
    if turn_cancelled {
        (
            WorkflowRpcState::Cancelled,
            Some(build_turn_error_response_json(
                "cancelled",
                "workflow agent turn cancelled",
            )),
            None,
        )
    } else if agent.turn_finish_seq == Some(agent.active_turn_seq) {
        let raw = agent.turn_finish_json.as_deref().unwrap_or("null");
        match serde_json::from_str::<serde_json::Value>(raw)
            .map_err(|_| "invalid_finish_json")
            .and_then(|val| build_turn_ok_response_json(agent, &val))
        {
            Ok(json) => (WorkflowRpcState::Completed, Some(json), None),
            Err(code) => (
                WorkflowRpcState::Failed,
                Some(build_turn_error_response_json(
                    code,
                    "workflow agent Finish payload exceeded budget or failed encoding",
                )),
                Some(code.to_owned()),
            ),
        }
    } else if !req.turn_completed {
        let msg = req
            .error_message
            .as_deref()
            .unwrap_or("workflow agent turn failed before Finish");
        (
            WorkflowRpcState::Failed,
            Some(build_turn_error_response_json("turn_failed", msg)),
            Some(sanitize_store_text(msg, WORKFLOW_ERROR_MAX_BYTES)),
        )
    } else if agent.active_schema_json.is_some() || agent.enable_write_tools {
        let msg = if agent.enable_write_tools {
            "writable workflow agent ended turn without calling Finish with a clean committed HEAD"
        } else {
            "workflow agent ended turn without calling Finish for required schema"
        };
        (
            WorkflowRpcState::Failed,
            Some(build_turn_error_response_json("missing_finish", msg)),
            Some(msg.to_owned()),
        )
    } else {
        let text = req.fallback_text.clone().unwrap_or_default();
        match build_turn_ok_response_json(agent, &serde_json::Value::String(text)) {
            Ok(json) => (WorkflowRpcState::Completed, Some(json), None),
            Err(code) => (
                WorkflowRpcState::Failed,
                Some(build_turn_error_response_json(
                    code,
                    "workflow agent output exceeded 240 KiB budget",
                )),
                Some(code.to_owned()),
            ),
        }
    }
}

macro_rules! workflow_agent_queries_impl {
    (
        $backend:ty,
        $db:ty,
        $begin_tx:literal,
        $for_update:literal,
        $max_fn:literal,
        $lock_runtime_fn:path,
        $check_account_fn:path,
        $check_caps_fn:path,
        $has_progressing_fn:path
    ) => {
        #[allow(clippy::too_many_lines)]
        impl $backend {
            pub(super) async fn check_or_reserve_workflow_rpc(
                &self,
                workflow_id: &str,
                rpc_id: &str,
                kind: WorkflowRpcKind,
                args_hash: &str,
                now_ms: i64,
            ) -> Result<RpcReserveOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflow_rpc_receipts::check_or_reserve_workflow_rpc").await?;
                let wf_sql = format!(
                    "SELECT state FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_state: Option<String> = sql::query_scalar(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if wf_state.as_deref() != Some("running") && wf_state.as_deref() != Some("starting")
                {
                    sql::commit(tx).await?;
                    return Ok(RpcReserveOutcome::WorkflowNotRunning);
                }
                let rcpt_sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2{}",
                    $for_update
                );
                if let Some(existing) = sql::query_as::<_, WorkflowRpcReceiptRow>(&rcpt_sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let receipt = existing.decode()?;
                    sql::commit(tx).await?;
                    if receipt.state == WorkflowRpcState::Cancelled {
                        return Ok(RpcReserveOutcome::Cancelled);
                    }
                    if receipt.args_hash != args_hash {
                        return Ok(RpcReserveOutcome::Conflict);
                    }
                    return Ok(RpcReserveOutcome::Replay(receipt));
                }
                let rcpt_count: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_rpc_receipts WHERE workflow_id = $1",
                )
                .bind(workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                if rcpt_count >= MAX_WORKFLOW_RECEIPTS {
                    sql::commit(tx).await?;
                    return Ok(RpcReserveOutcome::BudgetExceeded);
                }
                sql::query(
                    "INSERT INTO workflow_rpc_receipts \
                     (workflow_id, rpc_id, kind, args_hash, state, response_json, agent_id, \
                      created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, 'pending', NULL, NULL, $5, $5)",
                )
                .bind(workflow_id)
                .bind(rpc_id)
                .bind(kind.code())
                .bind(args_hash)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(RpcReserveOutcome::Reserved)
            }

            async fn check_workflow_and_pending_rpc_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                workflow_id: &str,
                rpc_id: &str,
            ) -> Result<Option<AdmitWorkflowAgentOutcome>> {
                let wf_sql = format!(
                    "SELECT state, plan_fence_pending FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_row: Option<(String, bool)> = sql::query_as(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut **tx)
                    .await?;
                let Some((wf_state, plan_fence)) = wf_row else {
                    return Ok(Some(AdmitWorkflowAgentOutcome::WorkflowNotRunning));
                };
                if (wf_state != "running" && wf_state != "starting") || plan_fence {
                    return Ok(Some(AdmitWorkflowAgentOutcome::WorkflowNotRunning));
                }
                let rcpt_sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2{}",
                    $for_update
                );
                let Some(rcpt_row) = sql::query_as::<_, WorkflowRpcReceiptRow>(&rcpt_sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .fetch_optional(&mut **tx)
                    .await?
                else {
                    return Ok(Some(AdmitWorkflowAgentOutcome::ReceiptCancelled));
                };
                let receipt = rcpt_row.decode()?;
                if receipt.state == WorkflowRpcState::Cancelled {
                    return Ok(Some(AdmitWorkflowAgentOutcome::ReceiptCancelled));
                }
                if receipt.state != WorkflowRpcState::Pending {
                    return Ok(Some(AdmitWorkflowAgentOutcome::ReceiptSettled(receipt)));
                }
                Ok(None)
            }

            pub(super) async fn admit_workflow_agent_run(
                &self,
                req: AdmitWorkflowAgentRun,
            ) -> Result<AdmitWorkflowAgentOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::admit_workflow_agent_run").await?;
                $lock_runtime_fn(&mut tx, &req.runtime_machine_id).await?;
                if !$check_account_fn(&mut tx, &req.owner_user_id, &req.provider_account_id).await?
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::AccountStopped);
                }
                if let Some(early) =
                    Self::check_workflow_and_pending_rpc_tx(&mut tx, &req.workflow_id, &req.rpc_id)
                        .await?
                {
                    sql::commit(tx).await?;
                    return Ok(early);
                }

                let count_q = |sql: &'static str| sql::query_scalar::<_, i64>(sql);
                let total_agents = count_q(
                    "SELECT COUNT(*) FROM workflow_agents WHERE workflow_id = $1",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                if total_agents >= MAX_TOTAL_AGENTS_PER_WORKFLOW {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::TotalAgentsLimitExceeded);
                }
                let retained_handles = count_q(
                    "SELECT COUNT(*) FROM workflow_agents \
                     WHERE workflow_id = $1 AND state IN ('starting', 'running', 'waiting')",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                if retained_handles >= MAX_RETAINED_HANDLES_PER_WORKFLOW {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::RetainedHandleLimitExceeded);
                }
                let active_turns = count_q(
                    "SELECT COUNT(*) FROM workflow_agents \
                     WHERE workflow_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                if active_turns >= MAX_ACTIVE_TURNS_PER_WORKFLOW {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::RetryableCapacity {
                        reason: "workflow_active_turn_limit",
                    });
                }
                if let Some(rejection) =
                    $check_caps_fn(&mut tx, &req.runtime_machine_id, 1, 1, None).await?
                {
                    let progressing = matches!(rejection, MachineChildCapRejection::TotalLimit)
                        && $has_progressing_fn(&mut tx, &req.runtime_machine_id).await?;
                    sql::rollback(tx).await?;
                    return Ok(match rejection {
                        MachineChildCapRejection::ActiveLimit => {
                            AdmitWorkflowAgentOutcome::RetryableCapacity {
                                reason: "machine_active_child_limit",
                            }
                        }
                        MachineChildCapRejection::TotalLimit if progressing => {
                            AdmitWorkflowAgentOutcome::RetryableCapacity {
                                reason: "machine_total_child_limit",
                            }
                        }
                        MachineChildCapRejection::TotalLimit => {
                            AdmitWorkflowAgentOutcome::PermanentCapacityExhausted
                        }
                    });
                }

                let role = req.role.as_deref().map(|r| sanitize_store_text(r, 256));
                let phase_name = req
                    .phase_name
                    .as_deref()
                    .map(|p| sanitize_store_text(p, 256));
                let system_prompt = req
                    .system_prompt
                    .as_deref()
                    .map(|p| sanitize_store_text(p, 64 * 1024));
                let ins_sql = format!(
                    "INSERT INTO workflow_agents \
                     (agent_id, workflow_id, parent_session_id, session_id, owner_user_id, \
                      provider_account_id, runtime_machine_id, target_machine_id, create_rpc_id, \
                      phase_name, role, type_name, workspace_mode, workspace_path, branch_name, \
                      model, enable_write_tools, enable_mcp_tools, system_prompt, single_shot, \
                      state, runtime_cleanup_confirmed, target_cleanup_confirmed, \
                      session_soft_deleted, cleanup_state, turn_count, active_turn_seq, \
                      active_turn_token, active_rpc_id, active_schema_rev, active_schema_json, \
                      created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                             $16, $17, $18, $19, $20, 'starting', FALSE, FALSE, FALSE, \
                             'unconfirmed', 1, 1, $21, $22, 1, $23, $24, $24) \
                     RETURNING {AGENT_COLS}"
                );
                let agent_row: WorkflowAgentRow = sql::query_as(&ins_sql)
                    .bind(&req.agent_id)
                    .bind(&req.workflow_id)
                    .bind(&req.parent_session_id)
                    .bind(&req.session_id)
                    .bind(&req.owner_user_id)
                    .bind(&req.provider_account_id)
                    .bind(&req.runtime_machine_id)
                    .bind(&req.target_machine_id)
                    .bind(&req.create_rpc_id)
                    .bind(phase_name.as_deref())
                    .bind(role.as_deref())
                    .bind(&req.type_name)
                    .bind(req.workspace_mode.code())
                    .bind(&req.workspace_path)
                    .bind(req.branch_name.as_deref())
                    .bind(&req.model)
                    .bind(req.enable_write_tools)
                    .bind(req.enable_mcp_tools)
                    .bind(system_prompt.as_deref())
                    .bind(req.single_shot)
                    .bind(&req.turn_token)
                    .bind(&req.rpc_id)
                    .bind(req.schema_json.as_deref())
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;

                let bind_rcpt = format!(
                    "UPDATE workflow_rpc_receipts \
                     SET agent_id = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE workflow_id = $1 AND rpc_id = $2",
                    $max_fn
                );
                sql::query(&bind_rcpt)
                    .bind(&req.workflow_id)
                    .bind(&req.rpc_id)
                    .bind(&req.agent_id)
                    .bind(req.now_ms)
                    .execute(&mut *tx)
                    .await?;

                sql::commit(tx).await?;
                Ok(AdmitWorkflowAgentOutcome::Admitted(Box::new(
                    agent_row.decode()?,
                )))
            }

            pub(super) async fn admit_workflow_agent_turn(
                &self,
                req: AdmitWorkflowAgentTurn,
            ) -> Result<AdmitWorkflowAgentOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::admit_workflow_agent_turn").await?;
                $lock_runtime_fn(&mut tx, &req.runtime_machine_id).await?;
                if !$check_account_fn(&mut tx, &req.owner_user_id, &req.provider_account_id).await?
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::AccountStopped);
                }
                if let Some(early) =
                    Self::check_workflow_and_pending_rpc_tx(&mut tx, &req.workflow_id, &req.rpc_id)
                        .await?
                {
                    sql::commit(tx).await?;
                    return Ok(early);
                }

                let agent_sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE workflow_id = $1 AND agent_id = $2{}",
                    $for_update
                );
                let Some(agent_row) = sql::query_as::<_, WorkflowAgentRow>(&agent_sql)
                    .bind(&req.workflow_id)
                    .bind(&req.agent_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::AgentNotFound);
                };
                let agent = agent_row.decode()?;
                if agent.single_shot {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::AgentSingleShot);
                }
                if agent.state != WorkflowAgentState::Waiting {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::AgentNotWaiting);
                }
                if agent.turn_count >= MAX_TURNS_PER_WORKFLOW_AGENT {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::TurnLimitExceeded);
                }

                let active_turns: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM workflow_agents \
                     WHERE workflow_id = $1 AND state IN ('starting', 'running')",
                )
                .bind(&req.workflow_id)
                .fetch_one(&mut *tx)
                .await?;
                if active_turns >= MAX_ACTIVE_TURNS_PER_WORKFLOW {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::RetryableCapacity {
                        reason: "workflow_active_turn_limit",
                    });
                }

                if $check_caps_fn(&mut tx, &req.runtime_machine_id, 1, 0, None)
                    .await?
                    .is_some()
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitWorkflowAgentOutcome::RetryableCapacity {
                        reason: "machine_active_child_limit",
                    });
                }

                let next_turn = agent.turn_count + 1;
                let upd_agent = format!(
                    "UPDATE workflow_agents \
                     SET state = 'running', \
                         turn_count = $3, \
                         active_turn_seq = $3, \
                         cancel_requested_turn_seq = NULL, \
                         active_turn_token = $4, \
                         active_rpc_id = $5, \
                         active_schema_rev = active_schema_rev + 1, \
                         active_schema_json = $6, \
                         active_dispatch_command_id = NULL, \
                         active_dispatch_worker_epoch = NULL, \
                         active_dispatch_floor_seq = 0, \
                         active_prompt_echo_seq = NULL, \
                         turn_finish_seq = NULL, \
                         turn_finish_json = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $7) \
                     WHERE workflow_id = $1 AND agent_id = $2 \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let updated: WorkflowAgentRow = sql::query_as(&upd_agent)
                    .bind(&req.workflow_id)
                    .bind(&req.agent_id)
                    .bind(next_turn)
                    .bind(&req.turn_token)
                    .bind(&req.rpc_id)
                    .bind(req.schema_json.as_deref())
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;

                let bind_rcpt = format!(
                    "UPDATE workflow_rpc_receipts \
                     SET agent_id = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE workflow_id = $1 AND rpc_id = $2",
                    $max_fn
                );
                sql::query(&bind_rcpt)
                    .bind(&req.workflow_id)
                    .bind(&req.rpc_id)
                    .bind(&req.agent_id)
                    .bind(req.now_ms)
                    .execute(&mut *tx)
                    .await?;

                sql::commit(tx).await?;
                Ok(AdmitWorkflowAgentOutcome::Admitted(Box::new(
                    updated.decode()?,
                )))
            }

            pub(super) async fn mark_workflow_agent_running(
                &self,
                agent_id: &str,
                expected_turn_seq: i32,
                workspace_path: Option<&str>,
                branch_name: Option<&str>,
                now_ms: i64,
            ) -> Result<Option<WorkflowAgentRecord>> {
                let sql = format!(
                    "UPDATE workflow_agents \
                     SET state = 'running', \
                         workspace_path = COALESCE($3, workspace_path), \
                         branch_name = COALESCE($4, branch_name), \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE agent_id = $1 AND active_turn_seq = $2 AND state = 'starting' \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let row: Option<WorkflowAgentRow> = sql::query_as(&sql)
                    .bind(agent_id)
                    .bind(expected_turn_seq)
                    .bind(workspace_path)
                    .bind(branch_name)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowAgentRow::decode).transpose()
            }

            pub(super) async fn record_workflow_agent_dispatch(
                &self,
                agent_id: &str,
                expected_turn_seq: i32,
                command_id: &str,
                worker_epoch: Option<&str>,
                floor: i64,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE workflow_agents \
                     SET active_dispatch_command_id = $3, \
                         active_dispatch_worker_epoch = COALESCE($4, active_dispatch_worker_epoch), \
                         active_dispatch_floor_seq = {}($6, COALESCE( \
                             (SELECT next_seq - 1 FROM sessions WHERE id = workflow_agents.session_id), \
                             0 \
                         )), \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE agent_id = $1 AND active_turn_seq = $2 \
                       AND state IN ('starting', 'running') \
                       AND (cancel_requested_turn_seq IS NULL OR cancel_requested_turn_seq <> active_turn_seq) \
                       AND EXISTS ( \
                           SELECT 1 FROM workflows w \
                           WHERE w.workflow_id = workflow_agents.workflow_id \
                             AND w.state IN ('starting', 'running') \
                             AND w.plan_fence_pending = FALSE \
                             AND w.clear_generation = 0 \
                       ) \
                       AND EXISTS ( \
                           SELECT 1 FROM workflow_rpc_receipts r \
                           WHERE r.workflow_id = workflow_agents.workflow_id \
                             AND r.rpc_id = workflow_agents.active_rpc_id \
                             AND r.state = 'pending' \
                       )",
                    $max_fn, $max_fn
                );
                let res = sql::query(&sql)
                    .bind(agent_id)
                    .bind(expected_turn_seq)
                    .bind(command_id)
                    .bind(worker_epoch)
                    .bind(now_ms)
                    .bind(floor)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }

            pub(super) async fn stamp_workflow_agent_prompt_echo(
                &self,
                child_session_id: &str,
                echo_seq: i64,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE workflow_agents \
                     SET active_prompt_echo_seq = COALESCE(active_prompt_echo_seq, $2), \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE session_id = $1 AND state IN ('starting', 'running') \
                       AND active_dispatch_command_id IS NOT NULL \
                       AND $2 > active_dispatch_floor_seq \
                       AND active_prompt_echo_seq IS NULL",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(child_session_id)
                    .bind(echo_seq)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }

            pub(super) async fn record_workflow_agent_finish(
                &self,
                req: RecordWorkflowAgentFinish,
            ) -> Result<RecordWorkflowAgentFinishOutcome> {
                anyhow::ensure!(
                    req.finish_json.len() <= WORKFLOW_FINISH_JSON_MAX_BYTES,
                    "finish_json exceeds 240 KiB cap"
                );
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::record_workflow_agent_finish").await?;
                let sel = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents WHERE agent_id = $1{}",
                    $for_update
                );
                let Some(row) = sql::query_as::<_, WorkflowAgentRow>(&sel)
                    .bind(&req.agent_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowAgentFinishOutcome::AgentNotRunning);
                };
                let agent = row.decode()?;
                if agent.state != WorkflowAgentState::Running
                    && agent.state != WorkflowAgentState::Starting
                {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowAgentFinishOutcome::AgentNotRunning);
                }
                if agent.active_turn_seq != req.turn_seq
                    || agent.active_turn_token.as_deref() != Some(req.turn_token.as_str())
                    || agent.active_dispatch_command_id.is_none()
                {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowAgentFinishOutcome::InvalidTurnOrToken);
                }
                if let Some(expected_epoch) = agent.active_dispatch_worker_epoch.as_deref()
                    && req.worker_epoch.as_deref() != Some(expected_epoch)
                {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowAgentFinishOutcome::InvalidTurnOrToken);
                }
                if agent.enable_write_tools {
                    let valid_sha = req.head_commit.as_deref().is_some_and(|sha| {
                        sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
                    });
                    if !valid_sha {
                        sql::commit(tx).await?;
                        return Ok(RecordWorkflowAgentFinishOutcome::InvalidTurnOrToken);
                    }
                }
                if agent.turn_finish_seq == Some(agent.active_turn_seq) {
                    sql::commit(tx).await?;
                    return Ok(RecordWorkflowAgentFinishOutcome::AlreadyFinished);
                }

                let upd = format!(
                    "UPDATE workflow_agents \
                     SET turn_finish_seq = $2, \
                         turn_finish_json = $3, \
                         last_head_commit = COALESCE($4, last_head_commit), \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE agent_id = $1 AND active_turn_seq = $2 AND turn_finish_seq IS NULL \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let updated: Option<WorkflowAgentRow> = sql::query_as(&upd)
                    .bind(&req.agent_id)
                    .bind(req.turn_seq)
                    .bind(&req.finish_json)
                    .bind(req.head_commit.as_deref())
                    .bind(req.now_ms)
                    .fetch_optional(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                match updated {
                    Some(r) => Ok(RecordWorkflowAgentFinishOutcome::Recorded(Box::new(
                        r.decode()?,
                    ))),
                    None => Ok(RecordWorkflowAgentFinishOutcome::AlreadyFinished),
                }
            }

            pub(super) async fn settle_workflow_agent_turn_end(
                &self,
                req: SettleWorkflowAgentTurnEnd,
            ) -> Result<Option<SettleWorkflowAgentTurnEndOutcome>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::settle_workflow_agent_turn_end").await?;
                let meta: Option<(String, Option<String>)> = sql::query_as(
                    "SELECT workflow_id, active_rpc_id FROM workflow_agents WHERE agent_id = $1",
                )
                .bind(&req.agent_id)
                .fetch_optional(&mut *tx)
                .await?;
                let Some((workflow_id, Some(rpc_id))) = meta else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };

                // Lock in strict total order: workflows -> workflow_rpc_receipts -> workflow_agents.
                let wf_sql = format!(
                    "SELECT state FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_state: Option<String> = sql::query_scalar(&wf_sql)
                    .bind(&workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let rcpt_sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2{}",
                    $for_update
                );
                let rcpt_row: Option<WorkflowRpcReceiptRow> = sql::query_as(&rcpt_sql)
                    .bind(&workflow_id)
                    .bind(&rpc_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let agent_sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents WHERE agent_id = $1{}",
                    $for_update
                );
                let Some(agent_row) = sql::query_as::<_, WorkflowAgentRow>(&agent_sql)
                    .bind(&req.agent_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let agent = agent_row.decode()?;
                if agent.active_turn_seq != req.expected_turn_seq
                    || agent.active_rpc_id.as_deref() != Some(rpc_id.as_str())
                    || !matches!(
                        agent.state,
                        WorkflowAgentState::Starting
                            | WorkflowAgentState::Running
                            | WorkflowAgentState::Stopping
                    )
                {
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                let rcpt = rcpt_row.map(WorkflowRpcReceiptRow::decode).transpose()?;
                let wf_running =
                    matches!(wf_state.as_deref(), Some("running" | "starting"));
                let turn_cancelled = agent.cancel_requested_turn_seq
                    == Some(agent.active_turn_seq)
                    || agent.state == WorkflowAgentState::Stopping
                    || !wf_running
                    || rcpt
                        .as_ref()
                        .is_some_and(|r| r.state == WorkflowRpcState::Cancelled);

                let (receipt_state, response_json, last_error) =
                    classify_turn_end_outcome(&agent, turn_cancelled, &req);

                let upd_rcpt = format!(
                    "UPDATE workflow_rpc_receipts \
                     SET state = $3, response_json = $4, \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE workflow_id = $1 AND rpc_id = $2 AND state = 'pending'",
                    $max_fn
                );
                let rcpt_updated = sql::query(&upd_rcpt)
                    .bind(&workflow_id)
                    .bind(&rpc_id)
                    .bind(receipt_state.code())
                    .bind(response_json.as_deref())
                    .bind(req.now_ms)
                    .execute(&mut *tx)
                    .await?;
                let effective_receipt_state = if rcpt_updated.rows_affected() == 1 {
                    receipt_state
                } else {
                    rcpt.map_or(receipt_state, |r| r.state)
                };

                let next_agent_state = if agent.single_shot
                    || !wf_running
                    || agent.state == WorkflowAgentState::Stopping
                {
                    "stopping"
                } else {
                    "waiting"
                };
                let upd_agent = format!(
                    "UPDATE workflow_agents \
                     SET state = $2, \
                         active_turn_token = NULL, \
                         active_rpc_id = NULL, \
                         cancel_requested_turn_seq = NULL, \
                         last_error = COALESCE($3, last_error), \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE agent_id = $1 \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let updated_agent: WorkflowAgentRow = sql::query_as(&upd_agent)
                    .bind(&req.agent_id)
                    .bind(next_agent_state)
                    .bind(last_error.as_deref())
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(Some(SettleWorkflowAgentTurnEndOutcome {
                    agent: updated_agent.decode()?,
                    rpc_id,
                    receipt_state: effective_receipt_state,
                    response_json,
                }))
            }

            pub(super) async fn cancel_workflow_rpc(
                &self,
                workflow_id: &str,
                rpc_id: &str,
                now_ms: i64,
            ) -> Result<CancelWorkflowRpcOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflow_rpc_receipts::cancel_workflow_rpc").await?;
                let wf_sql = format!(
                    "SELECT 1 FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_exists: Option<(i32,)> = sql::query_as(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if wf_exists.is_none() {
                    sql::commit(tx).await?;
                    return Ok(CancelWorkflowRpcOutcome {
                        cancelled: false,
                        already_settled: None,
                        affected_agent: None,
                    });
                }

                let rcpt_sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2{}",
                    $for_update
                );
                let existing = sql::query_as::<_, WorkflowRpcReceiptRow>(&rcpt_sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .fetch_optional(&mut *tx)
                    .await?;

                let Some(rcpt_row) = existing else {
                    sql::query(
                        "INSERT INTO workflow_rpc_receipts \
                         (workflow_id, rpc_id, kind, args_hash, state, response_json, agent_id, \
                          created_at_ms, updated_at_ms) \
                         VALUES ($1, $2, 'cancel_tombstone', 'cancel_tombstone', 'cancelled', \
                                 NULL, NULL, $3, $3)",
                    )
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(CancelWorkflowRpcOutcome {
                        cancelled: true,
                        already_settled: None,
                        affected_agent: None,
                    });
                };

                let rcpt = rcpt_row.decode()?;
                if rcpt.state != WorkflowRpcState::Pending {
                    sql::commit(tx).await?;
                    return Ok(CancelWorkflowRpcOutcome {
                        cancelled: rcpt.state == WorkflowRpcState::Cancelled,
                        already_settled: Some(rcpt.state),
                        affected_agent: None,
                    });
                }

                let cancel_sql = format!(
                    "UPDATE workflow_rpc_receipts \
                     SET state = 'cancelled', updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE workflow_id = $1 AND rpc_id = $2 AND state = 'pending'",
                    $max_fn
                );
                sql::query(&cancel_sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;

                let affected_agent = if let Some(agent_id) = rcpt.agent_id.as_deref() {
                    let agent_sql = format!(
                        "SELECT {AGENT_COLS} FROM workflow_agents WHERE agent_id = $1{}",
                        $for_update
                    );
                    if let Some(arow) = sql::query_as::<_, WorkflowAgentRow>(&agent_sql)
                        .bind(agent_id)
                        .fetch_optional(&mut *tx)
                        .await?
                    {
                        let agent = arow.decode()?;
                        let upd_agent = if agent.single_shot {
                            format!(
                                "UPDATE workflow_agents \
                                 SET state = CASE WHEN state IN ('starting', 'running', 'waiting') \
                                                  THEN 'stopping' ELSE state END, \
                                     updated_at_ms = {}(updated_at_ms + 1, $2) \
                                 WHERE agent_id = $1 \
                                 RETURNING {AGENT_COLS}",
                                $max_fn
                            )
                        } else {
                            format!(
                                "UPDATE workflow_agents \
                                 SET cancel_requested_turn_seq = CASE WHEN active_rpc_id = $3 \
                                     THEN active_turn_seq ELSE cancel_requested_turn_seq END, \
                                     updated_at_ms = {}(updated_at_ms + 1, $2) \
                                 WHERE agent_id = $1 \
                                 RETURNING {AGENT_COLS}",
                                $max_fn
                            )
                        };
                        let updated: WorkflowAgentRow = if agent.single_shot {
                            sql::query_as(&upd_agent)
                                .bind(agent_id)
                                .bind(now_ms)
                                .fetch_one(&mut *tx)
                                .await?
                        } else {
                            sql::query_as(&upd_agent)
                                .bind(agent_id)
                                .bind(now_ms)
                                .bind(rpc_id)
                                .fetch_one(&mut *tx)
                                .await?
                        };
                        Some(updated.decode()?)
                    } else {
                        None
                    }
                } else {
                    None
                };

                sql::commit(tx).await?;
                Ok(CancelWorkflowRpcOutcome {
                    cancelled: true,
                    already_settled: None,
                    affected_agent,
                })
            }

            pub(super) async fn request_workflow_agent_close(
                &self,
                workflow_id: &str,
                agent_id: &str,
                rpc_id: &str,
                args_hash: &str,
                now_ms: i64,
            ) -> Result<WorkflowAgentCloseOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::request_workflow_agent_close").await?;
                let wf_sql = format!(
                    "SELECT 1 FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_exists: Option<(i32,)> = sql::query_as(&wf_sql)
                    .bind(workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if wf_exists.is_none() {
                    sql::commit(tx).await?;
                    return Ok(WorkflowAgentCloseOutcome::AgentNotFound);
                }

                let rcpt_sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2{}",
                    $for_update
                );
                if let Some(existing) = sql::query_as::<_, WorkflowRpcReceiptRow>(&rcpt_sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let rcpt = existing.decode()?;
                    sql::commit(tx).await?;
                    if rcpt.args_hash != args_hash
                        && rcpt.state != WorkflowRpcState::Cancelled
                    {
                        return Ok(WorkflowAgentCloseOutcome::Conflict);
                    }
                    return Ok(WorkflowAgentCloseOutcome::Replay(rcpt));
                }

                let agent_sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE workflow_id = $1 AND agent_id = $2{}",
                    $for_update
                );
                let Some(arow) = sql::query_as::<_, WorkflowAgentRow>(&agent_sql)
                    .bind(workflow_id)
                    .bind(agent_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(WorkflowAgentCloseOutcome::AgentNotFound);
                };
                let _ = arow;

                let response_json = serde_json::json!({ "closed": true, "agent_id": agent_id }).to_string();
                sql::query(
                    "INSERT INTO workflow_rpc_receipts \
                     (workflow_id, rpc_id, kind, args_hash, state, response_json, agent_id, \
                      created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, 'agent_close', $3, 'completed', $4, $5, $6, $6)",
                )
                .bind(workflow_id)
                .bind(rpc_id)
                .bind(args_hash)
                .bind(&response_json)
                .bind(agent_id)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;

                let upd_agent = format!(
                    "UPDATE workflow_agents \
                     SET state = CASE WHEN state IN ('starting', 'running', 'waiting') \
                                      THEN 'stopping' ELSE state END, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE agent_id = $1 \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let updated: WorkflowAgentRow = sql::query_as(&upd_agent)
                    .bind(agent_id)
                    .bind(now_ms)
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(WorkflowAgentCloseOutcome::Closed(Box::new(
                    updated.decode()?,
                )))
            }

            pub(super) async fn update_workflow_agent_cleanup_flags(
                &self,
                agent_id: &str,
                runtime_confirmed: bool,
                target_confirmed: bool,
                session_soft_deleted: bool,
                failed_error: Option<&str>,
                now_ms: i64,
            ) -> Result<Option<WorkflowAgentCleanupOutcome>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_tx, "workflows::update_workflow_agent_cleanup_flags").await?;
                let wf_id: Option<String> = sql::query_scalar(
                    "SELECT workflow_id FROM workflow_agents WHERE agent_id = $1",
                )
                .bind(agent_id)
                .fetch_optional(&mut *tx)
                .await?;
                let Some(workflow_id) = wf_id else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };

                // Lock workflows -> workflow_agents in strict total order.
                let wf_sql = format!(
                    "SELECT state, target_cleanup_confirmed, cleanup_state \
                     FROM workflows WHERE workflow_id = $1{}",
                    $for_update
                );
                let wf_meta: Option<(String, bool, String)> = sql::query_as(&wf_sql)
                    .bind(&workflow_id)
                    .fetch_optional(&mut *tx)
                    .await?;

                let agent_sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents WHERE agent_id = $1{}",
                    $for_update
                );
                let Some(arow) = sql::query_as::<_, WorkflowAgentRow>(&agent_sql)
                    .bind(agent_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let agent = arow.decode()?;
                let new_rt = agent.runtime_cleanup_confirmed || runtime_confirmed;
                let new_tgt = agent.target_cleanup_confirmed || target_confirmed;
                let new_del = agent.session_soft_deleted || session_soft_deleted;
                let all_confirmed = new_rt && new_tgt && new_del;

                let mut next_state = agent.state;
                let next_error = failed_error
                    .map(|e| sanitize_store_text(e, WORKFLOW_ERROR_MAX_BYTES));
                if next_error.is_some() && next_state != WorkflowAgentState::Killed {
                    next_state = WorkflowAgentState::Failed;
                }
                // Preserve 'failed'; only transition 'stopping' -> 'killed' once all 3 flags confirm.
                if all_confirmed && next_state == WorkflowAgentState::Stopping {
                    next_state = WorkflowAgentState::Killed;
                }
                let cleanup_state = if all_confirmed {
                    "confirmed"
                } else {
                    "unconfirmed"
                };

                let upd_agent = format!(
                    "UPDATE workflow_agents \
                     SET runtime_cleanup_confirmed = $2, \
                         target_cleanup_confirmed = $3, \
                         session_soft_deleted = $4, \
                         cleanup_state = $5, \
                         state = $6, \
                         last_error = COALESCE($7, last_error), \
                         closed_at_ms = CASE WHEN $5 = 'confirmed' \
                                             THEN COALESCE(closed_at_ms, $8) \
                                             ELSE closed_at_ms END, \
                         updated_at_ms = {}(updated_at_ms + 1, $8) \
                     WHERE agent_id = $1 \
                     RETURNING {AGENT_COLS}",
                    $max_fn
                );
                let updated_agent: WorkflowAgentRow = sql::query_as(&upd_agent)
                    .bind(agent_id)
                    .bind(new_rt)
                    .bind(new_tgt)
                    .bind(new_del)
                    .bind(cleanup_state)
                    .bind(next_state.code())
                    .bind(next_error.as_deref())
                    .bind(now_ms)
                    .fetch_one(&mut *tx)
                    .await?;

                let mut workflow_confirmed = false;
                if all_confirmed
                    && let Some((wf_state, wf_tgt_confirmed, wf_cleanup)) = wf_meta
                    && wf_cleanup != "confirmed"
                    && wf_tgt_confirmed
                    && WorkflowState::parse(&wf_state).is_ok_and(WorkflowState::is_terminal)
                {
                    let remaining: i64 = sql::query_scalar(
                        "SELECT COUNT(*) FROM workflow_agents \
                         WHERE workflow_id = $1 AND cleanup_state <> 'confirmed'",
                    )
                    .bind(&workflow_id)
                    .fetch_one(&mut *tx)
                    .await?;
                    if remaining == 0 {
                        let upd_wf = format!(
                            "UPDATE workflows \
                             SET cleanup_state = 'confirmed', \
                                 updated_at_ms = {}(updated_at_ms + 1, $2) \
                             WHERE workflow_id = $1",
                            $max_fn
                        );
                        sql::query(&upd_wf)
                            .bind(&workflow_id)
                            .bind(now_ms)
                            .execute(&mut *tx)
                            .await?;
                        workflow_confirmed = true;
                    }
                }

                sql::commit(tx).await?;
                Ok(Some(WorkflowAgentCleanupOutcome {
                    agent: updated_agent.decode()?,
                    workflow_confirmed,
                }))
            }

            pub(super) async fn workflow_agent_by_id(
                &self,
                agent_id: &str,
            ) -> Result<Option<WorkflowAgentRecord>> {
                let sql = format!("SELECT {AGENT_COLS} FROM workflow_agents WHERE agent_id = $1");
                let row: Option<WorkflowAgentRow> = sql::query_as(&sql)
                    .bind(agent_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowAgentRow::decode).transpose()
            }

            pub(super) async fn workflow_agent_by_child_session(
                &self,
                child_session_id: &str,
            ) -> Result<Option<WorkflowAgentRecord>> {
                let sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents WHERE session_id = $1"
                );
                let row: Option<WorkflowAgentRow> = sql::query_as(&sql)
                    .bind(child_session_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowAgentRow::decode).transpose()
            }

            pub(super) async fn non_confirmed_workflow_agents(
                &self,
            ) -> Result<Vec<WorkflowAgentRecord>> {
                let sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE cleanup_state <> 'confirmed' \
                        OR state NOT IN ('killed', 'failed') \
                     ORDER BY updated_at_ms ASC, agent_id ASC"
                );
                let rows: Vec<WorkflowAgentRow> = sql::query_as(&sql).fetch_all(&self.pool).await?;
                rows.into_iter().map(WorkflowAgentRow::decode).collect()
            }

            pub(super) async fn active_or_unconfirmed_workflow_agents_for_account(
                &self,
                account_id: &str,
            ) -> Result<Vec<WorkflowAgentRecord>> {
                let sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE provider_account_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     ORDER BY created_at_ms ASC, agent_id ASC"
                );
                let rows: Vec<WorkflowAgentRow> = sql::query_as(&sql)
                    .bind(account_id)
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(WorkflowAgentRow::decode).collect()
            }

            pub(super) async fn workflow_rpc_receipt(
                &self,
                workflow_id: &str,
                rpc_id: &str,
            ) -> Result<Option<WorkflowRpcReceiptRecord>> {
                let sql = format!(
                    "SELECT {RECEIPT_COLS} FROM workflow_rpc_receipts \
                     WHERE workflow_id = $1 AND rpc_id = $2"
                );
                let row: Option<WorkflowRpcReceiptRow> = sql::query_as(&sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowRpcReceiptRow::decode).transpose()
            }

            pub(super) async fn workflow_agent_by_create_rpc_id(
                &self,
                workflow_id: &str,
                create_rpc_id: &str,
            ) -> Result<Option<WorkflowAgentRecord>> {
                let sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE workflow_id = $1 AND create_rpc_id = $2 \
                     ORDER BY created_at_ms ASC LIMIT 1"
                );
                let row: Option<WorkflowAgentRow> = sql::query_as(&sql)
                    .bind(workflow_id)
                    .bind(create_rpc_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(WorkflowAgentRow::decode).transpose()
            }

            pub(super) async fn running_workflow_agents_with_dispatch(
                &self,
            ) -> Result<Vec<WorkflowAgentRecord>> {
                let sql = format!(
                    "SELECT {AGENT_COLS} FROM workflow_agents \
                     WHERE state IN ('starting', 'running', 'stopping') \
                       AND active_rpc_id IS NOT NULL \
                       AND active_dispatch_command_id IS NOT NULL \
                     ORDER BY updated_at_ms ASC, agent_id ASC"
                );
                let rows: Vec<WorkflowAgentRow> = sql::query_as(&sql).fetch_all(&self.pool).await?;
                rows.into_iter().map(WorkflowAgentRow::decode).collect()
            }

            pub(super) async fn fail_orphaned_pending_rpc_receipts(
                &self,
                older_than_ms: i64,
                now_ms: i64,
            ) -> Result<u64> {
                let err_json = build_turn_error_response_json(
                    "rpc_orphaned",
                    "workflow RPC did not attach to an active child turn before Controller restart",
                );
                let sql = format!(
                    "UPDATE workflow_rpc_receipts \
                     SET state = 'failed', response_json = $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE state = 'pending' \
                       AND updated_at_ms < $1 \
                       AND NOT EXISTS ( \
                           SELECT 1 FROM workflow_agents a \
                           WHERE a.workflow_id = workflow_rpc_receipts.workflow_id \
                             AND a.active_rpc_id = workflow_rpc_receipts.rpc_id \
                             AND a.state IN ('starting', 'running', 'stopping') \
                       )",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(older_than_ms)
                    .bind(&err_json)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected())
            }

            pub(super) async fn settle_workflow_rpc_failure(
                &self,
                workflow_id: &str,
                rpc_id: &str,
                code: &str,
                message: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let err_json = build_turn_error_response_json(code, message);
                let sql = format!(
                    "UPDATE workflow_rpc_receipts \
                     SET state = 'failed', response_json = $3, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE workflow_id = $1 AND rpc_id = $2 AND state = 'pending'",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(workflow_id)
                    .bind(rpc_id)
                    .bind(&err_json)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }
        }
    };
}

workflow_agent_queries_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "GREATEST",
    lock_runtime_machine_cap_pg,
    check_account_active_pg,
    check_machine_child_caps_pg,
    has_progressing_children_pg
);

workflow_agent_queries_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "MAX",
    lock_runtime_machine_cap_sqlite,
    check_account_active_sqlite,
    check_machine_child_caps_sqlite,
    has_progressing_children_sqlite
);
