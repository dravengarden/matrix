//! Authenticated `MachineEvent::WorkflowRpc` handler, bounded capacity wait,
//! turn-authenticated `Finish` validation, and post-commit `TurnEnd` anchor
//! settlement.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::Notify;

use crate::acp::AgentCommand;
use crate::agent_model::Event;
use crate::machine_protocol::workflow::{RpcRequest, RpcResponse, WORKFLOW_AGENT_ID_PREFIX};
use crate::store::is_completed_turn_stop_reason;
use crate::store::workflows::{
    AdmitWorkflowAgentOutcome, AdmitWorkflowAgentRun, AdmitWorkflowAgentTurn,
    RecordWorkflowAgentFinish, RecordWorkflowAgentFinishOutcome, RecordWorkflowEvent,
    RecordWorkflowEventOutcome, RpcReserveOutcome, SettleWorkflowAgentTurnEnd,
    WorkflowAgentCloseOutcome, WorkflowAgentRecord, WorkflowAgentState, WorkflowAgentWorkspaceMode,
    WorkflowEventKind, WorkflowRecord, WorkflowRpcKind, WorkflowRpcState,
};

use super::super::AppState;
use super::schema::{validate_finish_value, validate_schema};
use super::spawn::{
    capacity_notify, cleanup_workflow_agent, dispatch_agent_turn, prepare_workflow_agent_session,
    resolve_child_model,
};
use super::{WorkflowError, now_ms};

const MAX_CAPACITY_WAIT_MS: u64 = 120_000;
const CANONICAL_SESSION_BRANCH_PREFIX: &str = "matrix/";
const LEGACY_SESSION_BRANCH_PREFIX: &str = "cowboy/";

fn workflow_agent_branch_name(
    mode: WorkflowAgentWorkspaceMode,
    session_id: &str,
    existing_branch: Option<&str>,
) -> Option<String> {
    if mode == WorkflowAgentWorkspaceMode::Inherit {
        return None;
    }
    if let Some(existing) = existing_branch
        && existing
            .strip_prefix(CANONICAL_SESSION_BRANCH_PREFIX)
            .or_else(|| existing.strip_prefix(LEGACY_SESSION_BRANCH_PREFIX))
            == Some(session_id)
    {
        return Some(existing.to_owned());
    }
    Some(format!("{CANONICAL_SESSION_BRANCH_PREFIX}{session_id}"))
}

type RpcWaiterMap = Mutex<HashMap<(String, String), Arc<Notify>>>;

static RPC_WAITERS: OnceLock<RpcWaiterMap> = OnceLock::new();

fn rpc_waiter_map() -> &'static RpcWaiterMap {
    RPC_WAITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_rpc_waiter(workflow_id: &str, rpc_id: &str) -> Arc<Notify> {
    let notify = Arc::new(Notify::new());
    rpc_waiter_map().lock().insert(
        (workflow_id.to_owned(), rpc_id.to_owned()),
        Arc::clone(&notify),
    );
    notify
}

pub(crate) fn notify_rpc_waiter(workflow_id: &str, rpc_id: &str) {
    if let Some(n) = rpc_waiter_map()
        .lock()
        .get(&(workflow_id.to_owned(), rpc_id.to_owned()))
        .cloned()
    {
        n.notify_waiters();
    }
}

fn unregister_rpc_waiter(workflow_id: &str, rpc_id: &str) {
    rpc_waiter_map()
        .lock()
        .remove(&(workflow_id.to_owned(), rpc_id.to_owned()));
}

fn hash_rpc(value: &impl serde::Serialize) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(&bytes);
    format!("{:x}", h.finalize())
}

fn rpc_err(code: &str, message: impl Into<String>, denied: bool) -> RpcResponse {
    RpcResponse::Error {
        code: code.to_owned(),
        message: message.into(),
        denied,
    }
}

fn replay_agent_receipt(
    receipt: &crate::store::workflows::WorkflowRpcReceiptRecord,
) -> RpcResponse {
    match receipt.state {
        WorkflowRpcState::Completed => {
            if let Some(raw) = receipt.response_json.as_deref()
                && let Ok(val) = serde_json::from_str::<Value>(raw)
            {
                return RpcResponse::AgentTurnOk {
                    agent_id: val
                        .get("agent_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    result: val.get("result").cloned().unwrap_or(Value::Null),
                    branch_name: val
                        .get("branch_name")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    head_commit: val
                        .get("head_commit")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
            }
            rpc_err(
                "receipt_corrupt",
                "stored agent receipt missing payload",
                false,
            )
        }
        WorkflowRpcState::Cancelled => rpc_err("cancelled", "workflow RPC cancelled", false),
        WorkflowRpcState::Failed => {
            let msg = receipt
                .response_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| "workflow agent turn failed".to_owned());
            rpc_err("agent_turn_failed", msg, false)
        }
        WorkflowRpcState::Pending => rpc_err("in_progress", "workflow RPC still pending", false),
    }
}

/// Entry point for one `MachineEvent::WorkflowRpc` from Target Machine.
pub async fn handle_workflow_rpc(
    state: Arc<AppState>,
    source_machine_id: String,
    workflow_id: String,
    run_incarnation: String,
    rpc_id: String,
    request: RpcRequest,
) {
    let response = execute_rpc(
        &state,
        &source_machine_id,
        &workflow_id,
        &run_incarnation,
        &rpc_id,
        request,
    )
    .await;
    let _ = state.machine_control.send_workflow_rpc_reply(
        &source_machine_id,
        workflow_id,
        run_incarnation,
        rpc_id,
        response,
    );
}

async fn execute_rpc(
    state: &Arc<AppState>,
    source_machine_id: &str,
    workflow_id: &str,
    run_incarnation: &str,
    rpc_id: &str,
    request: RpcRequest,
) -> RpcResponse {
    let Some(store) = state.store.as_ref() else {
        return rpc_err("storage_unavailable", "durable storage unavailable", false);
    };
    let Ok(Some(wf)) = store.get_workflow_by_id(workflow_id).await else {
        return rpc_err("workflow_not_found", "workflow not found", true);
    };
    if wf.target_machine_id != source_machine_id || wf.run_incarnation != run_incarnation {
        return rpc_err(
            "unauthorized_workflow_rpc",
            "workflow RPC machine or incarnation mismatch",
            true,
        );
    }

    match request {
        RpcRequest::Log { body, phase_name } => {
            handle_event_rpc(
                state,
                store,
                &wf,
                rpc_id,
                WorkflowEventKind::Log,
                phase_name,
                body,
            )
            .await
        }
        RpcRequest::Phase { name } => {
            handle_event_rpc(
                state,
                store,
                &wf,
                rpc_id,
                WorkflowEventKind::Phase,
                Some(name.clone()),
                name,
            )
            .await
        }
        RpcRequest::Trajectory {
            last,
            types,
            tools,
            min_index,
            max_index,
        } => handle_trajectory_rpc(&wf, last, types, tools, min_index, max_index),
        RpcRequest::CowboyRead { code: _ } => handle_cowboy_read_rpc(),
        RpcRequest::AgentClose {
            agent_id,
            create_rpc_id,
        } => {
            handle_agent_close_rpc(
                state,
                store,
                workflow_id,
                rpc_id,
                &agent_id,
                create_rpc_id.as_deref(),
            )
            .await
        }
        RpcRequest::CancelRpc { target_rpc_id } => {
            handle_cancel_rpc(state, store, workflow_id, &target_rpc_id).await
        }
        RpcRequest::AgentRun {
            prompt,
            schema,
            role,
            type_name,
            workspace,
            model,
            phase_name,
        } => {
            handle_agent_call(
                state,
                &wf,
                rpc_id,
                AgentCallSpec {
                    single_shot: true,
                    existing_agent_id: None,
                    create_rpc_id: rpc_id.to_owned(),
                    standing_prompt: None,
                    prompt,
                    schema,
                    role,
                    type_name,
                    workspace,
                    model,
                    phase_name,
                },
            )
            .await
        }
        RpcRequest::AgentTurn {
            agent_id,
            create_rpc_id,
            standing_prompt,
            prompt,
            schema,
            role,
            type_name,
            workspace,
            model,
            phase_name,
        } => {
            handle_agent_call(
                state,
                &wf,
                rpc_id,
                AgentCallSpec {
                    single_shot: false,
                    existing_agent_id: agent_id,
                    create_rpc_id,
                    standing_prompt,
                    prompt,
                    schema,
                    role,
                    type_name,
                    workspace,
                    model,
                    phase_name,
                },
            )
            .await
        }
    }
}

struct AgentCallSpec {
    single_shot: bool,
    existing_agent_id: Option<String>,
    create_rpc_id: String,
    standing_prompt: Option<String>,
    prompt: String,
    schema: Value,
    role: Option<String>,
    type_name: String,
    workspace: String,
    model: Option<String>,
    phase_name: Option<String>,
}

async fn handle_event_rpc(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    wf: &WorkflowRecord,
    rpc_id: &str,
    kind: WorkflowEventKind,
    phase_name: Option<String>,
    body: String,
) -> RpcResponse {
    let op_name = if kind == WorkflowEventKind::Phase {
        "phase"
    } else {
        "log"
    };
    let args_hash = hash_rpc(&json!({"op": op_name, "body": body, "phase_name": phase_name}));
    match store
        .record_workflow_event(RecordWorkflowEvent {
            workflow_id: wf.workflow_id.clone(),
            rpc_id: rpc_id.to_owned(),
            args_hash,
            kind,
            phase_name,
            body,
            now_ms: now_ms(),
        })
        .await
    {
        Ok(RecordWorkflowEventOutcome::Recorded(ev)) => {
            state.hub.broadcast_workflow_updated(
                &wf.parent_session_id,
                &wf.workflow_id,
                wf.state.code(),
            );
            RpcResponse::Ok { seq: Some(ev.seq) }
        }
        Ok(RecordWorkflowEventOutcome::Replay(rcpt)) => {
            let seq = rcpt
                .response_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|v| v.get("seq").and_then(Value::as_i64));
            RpcResponse::Ok { seq }
        }
        Ok(RecordWorkflowEventOutcome::BudgetExceeded) => RpcResponse::Ok { seq: None },
        Ok(RecordWorkflowEventOutcome::Cancelled) => rpc_err("cancelled", "RPC cancelled", false),
        Ok(RecordWorkflowEventOutcome::Conflict) => {
            rpc_err("rpc_conflict", "rpc_id reused with different args", false)
        }
        Ok(RecordWorkflowEventOutcome::WorkflowNotRunning) => rpc_err(
            "workflow_not_running",
            "workflow is no longer running",
            false,
        ),
        Err(e) => rpc_err("storage_error", e.to_string(), false),
    }
}

fn handle_trajectory_rpc(
    wf: &WorkflowRecord,
    last: Option<usize>,
    types: Option<Vec<String>>,
    tools: Option<Vec<String>>,
    min_index: Option<i64>,
    max_index: Option<i64>,
) -> RpcResponse {
    let all: Vec<Value> = serde_json::from_str(&wf.trajectory_snapshot_json).unwrap_or_default();
    let types_set: Option<HashSet<String>> = types.map(|v| v.into_iter().collect());
    let tools_set: Option<HashSet<String>> = tools.map(|v| v.into_iter().collect());
    let mut filtered: Vec<Value> = all
        .into_iter()
        .filter(|step| {
            if let Some(ref ts) = types_set
                && !step
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| ts.contains(t))
            {
                return false;
            }
            if let Some(ref tls) = tools_set
                && !step
                    .get("tool")
                    .and_then(Value::as_str)
                    .is_some_and(|t| tls.contains(t))
            {
                return false;
            }
            let idx = step.get("index").and_then(Value::as_i64).unwrap_or(0);
            if min_index.is_some_and(|min_i| idx < min_i)
                || max_index.is_some_and(|max_i| idx > max_i)
            {
                return false;
            }
            true
        })
        .collect();
    if let Some(n) = last {
        if n == 0 {
            filtered.clear();
        } else if filtered.len() > n {
            filtered = filtered.split_off(filtered.len() - n);
        }
    }
    RpcResponse::Trajectory { steps: filtered }
}

fn handle_cowboy_read_rpc() -> RpcResponse {
    rpc_err(
        "cowboy_read_unavailable",
        "call_tool(\"cowboy_read\") is not enabled for Target-hosted workflow scripts; use ReadFile/SearchFiles/RunCommand or agent()",
        true,
    )
}

async fn handle_agent_close_rpc(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    workflow_id: &str,
    rpc_id: &str,
    agent_id: &str,
    create_rpc_id: Option<&str>,
) -> RpcResponse {
    let resolved_agent_id = if !agent_id.is_empty() {
        agent_id.to_owned()
    } else if let Some(cid) = create_rpc_id.filter(|s| !s.is_empty()) {
        match store
            .workflow_agent_by_create_rpc_id(workflow_id, cid)
            .await
        {
            Ok(Some(existing)) => existing.agent_id,
            Ok(None) => return RpcResponse::Ok { seq: None },
            Err(e) => return rpc_err("storage_error", e.to_string(), false),
        }
    } else {
        return RpcResponse::Ok { seq: None };
    };
    let args_hash = hash_rpc(&json!({"op": "agent_close", "agent_id": resolved_agent_id}));
    match store
        .request_workflow_agent_close(
            workflow_id,
            &resolved_agent_id,
            rpc_id,
            &args_hash,
            now_ms(),
        )
        .await
    {
        Ok(WorkflowAgentCloseOutcome::Closed(agent)) => {
            let st = Arc::clone(state);
            tokio::spawn(async move {
                let _ = cleanup_workflow_agent(&st, &agent).await;
            });
            RpcResponse::Ok { seq: None }
        }
        Ok(WorkflowAgentCloseOutcome::Replay(_)) => RpcResponse::Ok { seq: None },
        Ok(WorkflowAgentCloseOutcome::Conflict) => {
            rpc_err("rpc_conflict", "agent_close rpc_id conflict", false)
        }
        Ok(WorkflowAgentCloseOutcome::AgentNotFound) => {
            rpc_err("agent_not_found", "workflow agent not found", false)
        }
        Err(e) => rpc_err("storage_error", e.to_string(), false),
    }
}

async fn handle_cancel_rpc(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    workflow_id: &str,
    target_rpc_id: &str,
) -> RpcResponse {
    match store
        .cancel_workflow_rpc(workflow_id, target_rpc_id, now_ms())
        .await
    {
        Ok(out) => {
            notify_rpc_waiter(workflow_id, target_rpc_id);
            if let Some(agent) = out.affected_agent {
                let _ = state
                    .supervisor
                    .send(&agent.session_id, AgentCommand::Cancel);
                if agent.single_shot {
                    let st = Arc::clone(state);
                    tokio::spawn(async move {
                        cleanup_workflow_agent(&st, &agent).await;
                    });
                }
            }
            RpcResponse::Ok { seq: None }
        }
        Err(e) => rpc_err("storage_error", e.to_string(), false),
    }
}

#[allow(clippy::result_large_err)]
async fn reserve_agent_rpc_receipt(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    wf: &WorkflowRecord,
    rpc_id: &str,
    spec: &AgentCallSpec,
    schema_json: &Option<String>,
) -> std::result::Result<(), RpcResponse> {
    let rpc_kind = if spec.existing_agent_id.is_some() {
        WorkflowRpcKind::AgentTurn
    } else {
        WorkflowRpcKind::AgentRun
    };
    let args_hash = hash_rpc(&json!({
        "single_shot": spec.single_shot,
        "agent_id": spec.existing_agent_id,
        "create_rpc_id": spec.create_rpc_id,
        "prompt": spec.prompt,
        "schema": schema_json,
        "role": spec.role,
        "type_name": spec.type_name,
        "workspace": spec.workspace,
        "model": spec.model,
    }));
    match store
        .check_or_reserve_workflow_rpc(&wf.workflow_id, rpc_id, rpc_kind, &args_hash, now_ms())
        .await
    {
        Ok(RpcReserveOutcome::Reserved) => Ok(()),
        Ok(RpcReserveOutcome::Replay(rcpt)) => {
            if rcpt.state != WorkflowRpcState::Pending {
                Err(replay_agent_receipt(&rcpt))
            } else {
                Err(await_rpc_settlement(state, wf, rpc_id).await)
            }
        }
        Ok(RpcReserveOutcome::BudgetExceeded) => Err(rpc_err(
            "rpc_budget_exceeded",
            "maximum workflow RPC receipts (2500) reached",
            true,
        )),
        Ok(RpcReserveOutcome::Cancelled) => {
            Err(rpc_err("cancelled", "workflow agent RPC cancelled", false))
        }
        Ok(RpcReserveOutcome::Conflict) => Err(rpc_err(
            "rpc_conflict",
            "rpc_id reused with different args",
            false,
        )),
        Ok(RpcReserveOutcome::WorkflowNotRunning) => Err(rpc_err(
            "workflow_not_running",
            "workflow is no longer running",
            false,
        )),
        Err(e) => Err(rpc_err("storage_error", e.to_string(), false)),
    }
}

#[derive(Debug)]
struct ResolvedAgentTypePolicy {
    enable_write_tools: bool,
    enable_mcp_tools: bool,
    system_prompt: Option<String>,
}

struct ResolvedAgentCallContext {
    parent_meta: crate::core::SessionMeta,
    parent_binding: crate::execution_environment::BindingV1,
    workspace_mode: WorkflowAgentWorkspaceMode,
    resolved_model: String,
    explicit_model: bool,
    type_policy: ResolvedAgentTypePolicy,
}

fn resolve_agent_type_policy(
    wf: &WorkflowRecord,
    type_name: &str,
    workspace_mode: WorkflowAgentWorkspaceMode,
) -> std::result::Result<ResolvedAgentTypePolicy, (&'static str, String)> {
    let is_inherit = workspace_mode == WorkflowAgentWorkspaceMode::Inherit;
    match type_name {
        "research" => Ok(ResolvedAgentTypePolicy {
            enable_write_tools: false,
            enable_mcp_tools: false,
            system_prompt: None,
        }),
        "self" => Ok(ResolvedAgentTypePolicy {
            enable_write_tools: !is_inherit,
            // Read-only inherit children must disable arbitrary MCP tools to satisfy
            // WorkflowAgentLaunchPolicy::validate().
            enable_mcp_tools: !is_inherit,
            system_prompt: None,
        }),
        other => {
            let defs: Vec<crate::store::subagents::SubagentDefinitionRecord> =
                serde_json::from_str(&wf.definitions_json).unwrap_or_default();
            let Some(def) = defs.into_iter().find(|d| d.name == other) else {
                return Err((
                    "unknown_agent_type",
                    format!(
                        "unknown workflow agent type {other:?}; define it with DefineSubagent before starting the workflow"
                    ),
                ));
            };
            if def.enable_write_tools && is_inherit {
                return Err((
                    "invalid_workspace_policy",
                    format!(
                        "writable custom agent type {other:?} requires workspace=\"share\" or \"branch\", not \"inherit\""
                    ),
                ));
            }
            Ok(ResolvedAgentTypePolicy {
                enable_write_tools: def.enable_write_tools,
                // Read-only workflow agents (including read-only custom types on
                // share/branch) must disable arbitrary MCP tools to satisfy
                // WorkflowAgentLaunchPolicy::validate().
                enable_mcp_tools: def.enable_write_tools && def.enable_mcp_tools && !is_inherit,
                system_prompt: (!def.system_prompt.trim().is_empty()).then_some(def.system_prompt),
            })
        }
    }
}

async fn fail_reserved_rpc(
    store: &crate::store::Store,
    workflow_id: &str,
    rpc_id: &str,
    code: &str,
    message: String,
    denied: bool,
) -> RpcResponse {
    let _ = store
        .settle_workflow_rpc_failure(workflow_id, rpc_id, code, &message, now_ms())
        .await;
    notify_rpc_waiter(workflow_id, rpc_id);
    rpc_err(code, message, denied)
}

#[allow(clippy::result_large_err)]
async fn resolve_agent_call_context(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    wf: &WorkflowRecord,
    rpc_id: &str,
    spec: &mut AgentCallSpec,
) -> std::result::Result<ResolvedAgentCallContext, RpcResponse> {
    // Re-check authoritative parent mode on every child admission so a Plan
    // downgrade never races past workflow start.
    if super::confirmed_session_mode(&state.hub, &wf.parent_session_id).as_deref()
        != Some("default")
    {
        let st = Arc::clone(state);
        let parent_id = wf.parent_session_id.clone();
        tokio::spawn(async move {
            super::cancel_workflows_for_parent(&st, &parent_id, true, "plan_mode_downgrade").await;
        });
        return Err(fail_reserved_rpc(
            store,
            &wf.workflow_id,
            rpc_id,
            "plan_mode_denied",
            "parent session is no longer in default mode".to_owned(),
            true,
        )
        .await);
    }

    // Multi-turn handle recovery: if Python's first turn was cancelled before
    // learning `agent_id`, resolve the existing handle by `(workflow_id, create_rpc_id)`.
    if !spec.single_shot
        && spec.existing_agent_id.is_none()
        && !spec.create_rpc_id.is_empty()
        && let Ok(Some(existing)) = store
            .workflow_agent_by_create_rpc_id(&wf.workflow_id, &spec.create_rpc_id)
            .await
    {
        spec.existing_agent_id = Some(existing.agent_id);
    }

    let Some(parent_info) = state.hub.session_info(&wf.parent_session_id) else {
        return Err(fail_reserved_rpc(
            store,
            &wf.workflow_id,
            rpc_id,
            "parent_missing",
            "parent session missing".to_owned(),
            false,
        )
        .await);
    };
    let Some(parent_binding) = parent_info
        .meta
        .execution_binding
        .as_ref()
        .and_then(|b| b.decode().ok())
    else {
        return Err(fail_reserved_rpc(
            store,
            &wf.workflow_id,
            rpc_id,
            "binding_missing",
            "parent execution binding missing".to_owned(),
            false,
        )
        .await);
    };
    let (resolved_model, explicit_model) =
        match resolve_child_model(state, &wf.parent_session_id, spec.model.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                return Err(fail_reserved_rpc(
                    store,
                    &wf.workflow_id,
                    rpc_id,
                    e.code,
                    e.message,
                    true,
                )
                .await);
            }
        };
    let workspace_mode = match spec.workspace.as_str() {
        "inherit" => WorkflowAgentWorkspaceMode::Inherit,
        "share" => WorkflowAgentWorkspaceMode::Share,
        "branch" => WorkflowAgentWorkspaceMode::Branch,
        other => {
            return Err(fail_reserved_rpc(
                store,
                &wf.workflow_id,
                rpc_id,
                "invalid_workspace",
                format!("unsupported workspace mode {other:?}"),
                true,
            )
            .await);
        }
    };
    let type_policy = match resolve_agent_type_policy(wf, &spec.type_name, workspace_mode) {
        Ok(p) => p,
        Err((code, msg)) => {
            return Err(fail_reserved_rpc(store, &wf.workflow_id, rpc_id, code, msg, true).await);
        }
    };
    Ok(ResolvedAgentCallContext {
        parent_meta: parent_info.meta,
        parent_binding,
        workspace_mode,
        resolved_model,
        explicit_model,
        type_policy,
    })
}

async fn handle_agent_call(
    state: &Arc<AppState>,
    wf: &WorkflowRecord,
    rpc_id: &str,
    mut spec: AgentCallSpec,
) -> RpcResponse {
    let Some(store) = state.store.as_ref() else {
        return rpc_err("storage_unavailable", "storage unavailable", false);
    };
    let schema_json = if spec.schema.is_null() {
        None
    } else {
        match validate_schema(&spec.schema) {
            Ok(compact) => Some(compact),
            Err(msg) => return rpc_err("invalid_schema", msg, true),
        }
    };
    if let Err(resp) =
        reserve_agent_rpc_receipt(state, store, wf, rpc_id, &spec, &schema_json).await
    {
        return resp;
    }

    let ctx = match resolve_agent_call_context(state, store, wf, rpc_id, &mut spec).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let is_follow_up = spec.existing_agent_id.is_some();

    let admitted_agent = match admit_agent_with_capacity_wait(
        state,
        store,
        wf,
        rpc_id,
        &spec,
        &ctx.parent_binding,
        ctx.workspace_mode,
        &ctx.resolved_model,
        &ctx.type_policy,
        &schema_json,
    )
    .await
    {
        Ok(agent) => agent,
        Err(resp) => {
            if let RpcResponse::Error { code, message, .. } = &resp {
                let _ = store
                    .settle_workflow_rpc_failure(&wf.workflow_id, rpc_id, code, message, now_ms())
                    .await;
                notify_rpc_waiter(&wf.workflow_id, rpc_id);
            }
            return resp;
        }
    };

    state
        .hub
        .broadcast_workflow_updated(&wf.parent_session_id, &wf.workflow_id, wf.state.code());

    let active_agent = match prepare_or_reuse_agent(
        state,
        store,
        &ctx.parent_meta,
        &ctx.parent_binding,
        admitted_agent,
        is_follow_up,
        ctx.explicit_model,
    )
    .await
    {
        Ok(agent) => agent,
        Err(resp) => return resp,
    };

    if let Err(err) = dispatch_agent_turn(
        state,
        store,
        &active_agent,
        &spec.prompt,
        spec.standing_prompt.as_deref(),
    )
    .await
    {
        let _ = store
            .settle_workflow_agent_turn_end(SettleWorkflowAgentTurnEnd {
                agent_id: active_agent.agent_id.clone(),
                expected_turn_seq: active_agent.active_turn_seq,
                turn_completed: false,
                fallback_text: None,
                error_message: Some(err.message.clone()),
                now_ms: now_ms(),
            })
            .await;
        notify_rpc_waiter(&wf.workflow_id, rpc_id);
        return rpc_err(err.code, err.message, false);
    }

    await_rpc_settlement(state, wf, rpc_id).await
}

#[allow(clippy::too_many_arguments, clippy::result_large_err)]
async fn admit_agent_with_capacity_wait(
    state: &AppState,
    store: &crate::store::Store,
    wf: &WorkflowRecord,
    rpc_id: &str,
    spec: &AgentCallSpec,
    parent_binding: &crate::execution_environment::BindingV1,
    workspace_mode: WorkflowAgentWorkspaceMode,
    resolved_model: &str,
    type_policy: &ResolvedAgentTypePolicy,
    schema_json: &Option<String>,
) -> Result<WorkflowAgentRecord, RpcResponse> {
    let wait_deadline = Instant::now() + Duration::from_millis(MAX_CAPACITY_WAIT_MS);
    let cap_notify = capacity_notify(&wf.runtime_machine_id);
    let turn_token = format!("wftt-{}", uuid::Uuid::new_v4().simple());

    loop {
        let outcome = if let Some(ref existing_id) = spec.existing_agent_id {
            store
                .admit_workflow_agent_turn(AdmitWorkflowAgentTurn {
                    workflow_id: wf.workflow_id.clone(),
                    agent_id: existing_id.clone(),
                    rpc_id: rpc_id.to_owned(),
                    owner_user_id: wf.owner_user_id.clone(),
                    provider_account_id: wf.provider_account_id.clone(),
                    runtime_machine_id: wf.runtime_machine_id.clone(),
                    turn_token: turn_token.clone(),
                    schema_json: schema_json.clone(),
                    now_ms: now_ms(),
                })
                .await
        } else {
            // A running workflow's fresh agent is a new child: the owner may
            // have switched the Account to owner-started only since it began,
            // including while this call waited for capacity. Turns of an
            // existing agent keep their admission.
            refuse_new_agent(state, &wf.parent_session_id).await?;
            let new_agent_id = format!(
                "{WORKFLOW_AGENT_ID_PREFIX}{}",
                &uuid::Uuid::new_v4().simple().to_string()[..12]
            );
            let child_session_id = format!(
                "sess-wf-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..12]
            );
            store
                .admit_workflow_agent_run(AdmitWorkflowAgentRun {
                    agent_id: new_agent_id,
                    workflow_id: wf.workflow_id.clone(),
                    parent_session_id: wf.parent_session_id.clone(),
                    session_id: child_session_id,
                    owner_user_id: wf.owner_user_id.clone(),
                    provider_account_id: wf.provider_account_id.clone(),
                    runtime_machine_id: wf.runtime_machine_id.clone(),
                    target_machine_id: wf.target_machine_id.clone(),
                    create_rpc_id: spec.create_rpc_id.clone(),
                    rpc_id: rpc_id.to_owned(),
                    phase_name: spec.phase_name.clone(),
                    role: spec.role.clone(),
                    type_name: spec.type_name.clone(),
                    workspace_mode,
                    workspace_path: parent_binding.workspace.cwd.clone(),
                    branch_name: None,
                    model: resolved_model.to_owned(),
                    enable_write_tools: type_policy.enable_write_tools,
                    enable_mcp_tools: type_policy.enable_mcp_tools,
                    system_prompt: type_policy.system_prompt.clone(),
                    single_shot: spec.single_shot,
                    turn_token: turn_token.clone(),
                    schema_json: schema_json.clone(),
                    now_ms: now_ms(),
                })
                .await
        };

        match outcome {
            Ok(AdmitWorkflowAgentOutcome::Admitted(agent)) => return Ok(*agent),
            Ok(AdmitWorkflowAgentOutcome::RetryableCapacity { reason }) => {
                if Instant::now() >= wait_deadline || now_ms() >= wf.deadline_ms {
                    return Err(rpc_err(
                        "capacity_wait_timeout",
                        format!("timed out waiting for runtime child capacity ({reason})"),
                        false,
                    ));
                }
                let _ = tokio::time::timeout(Duration::from_secs(2), cap_notify.notified()).await;
            }
            Ok(other) => return Err(map_admit_rejection(other)),
            Err(e) => return Err(rpc_err("storage_error", e.to_string(), false)),
        }
    }
}

#[allow(clippy::result_large_err)]
async fn refuse_new_agent(state: &AppState, parent_session_id: &str) -> Result<(), RpcResponse> {
    crate::server::agents::initiated::child_of_allowed(state, parent_session_id)
        .await
        .map_err(|refusal| rpc_err(refusal.code, refusal.message(), false))
}

fn map_admit_rejection(outcome: AdmitWorkflowAgentOutcome) -> RpcResponse {
    match outcome {
        AdmitWorkflowAgentOutcome::PermanentCapacityExhausted => rpc_err(
            "capacity_exhausted",
            "runtime Machine child capacity exhausted with zero progressing children",
            false,
        ),
        AdmitWorkflowAgentOutcome::RetainedHandleLimitExceeded => rpc_err(
            "retained_handle_limit_exceeded",
            "maximum retained workflow agent handles (12) reached",
            false,
        ),
        AdmitWorkflowAgentOutcome::TotalAgentsLimitExceeded => rpc_err(
            "total_agents_limit_exceeded",
            "maximum total workflow agents (48) reached",
            false,
        ),
        AdmitWorkflowAgentOutcome::TurnLimitExceeded => rpc_err(
            "turn_limit_exceeded",
            "maximum turns per workflow agent handle (30) reached",
            false,
        ),
        AdmitWorkflowAgentOutcome::WorkflowNotRunning => rpc_err(
            "workflow_not_running",
            "workflow is no longer running",
            false,
        ),
        AdmitWorkflowAgentOutcome::ReceiptCancelled => {
            rpc_err("cancelled", "workflow agent RPC cancelled", false)
        }
        AdmitWorkflowAgentOutcome::ReceiptSettled(rcpt) => replay_agent_receipt(&rcpt),
        AdmitWorkflowAgentOutcome::AccountStopped => rpc_err(
            "account_stopped",
            "provider account stopped or revoking",
            true,
        ),
        AdmitWorkflowAgentOutcome::AgentNotFound => {
            rpc_err("agent_not_found", "workflow agent not found", false)
        }
        AdmitWorkflowAgentOutcome::AgentNotWaiting => {
            rpc_err("agent_busy", "workflow agent handle is not idle", false)
        }
        AdmitWorkflowAgentOutcome::AgentSingleShot => rpc_err(
            "agent_single_shot",
            "single-shot agent cannot take follow-up turns",
            false,
        ),
        AdmitWorkflowAgentOutcome::Admitted(_)
        | AdmitWorkflowAgentOutcome::RetryableCapacity { .. } => {
            rpc_err("internal_error", "unexpected admission outcome", false)
        }
    }
}

#[allow(clippy::result_large_err)]
async fn prepare_or_reuse_agent(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    parent_meta: &crate::core::SessionMeta,
    parent_binding: &crate::execution_environment::BindingV1,
    admitted_agent: WorkflowAgentRecord,
    is_follow_up: bool,
    explicit_model: bool,
) -> Result<WorkflowAgentRecord, RpcResponse> {
    if is_follow_up {
        return Ok(admitted_agent);
    }
    match prepare_workflow_agent_session(
        state,
        store,
        parent_meta,
        parent_binding,
        &admitted_agent,
        explicit_model,
    )
    .await
    {
        Ok(child_binding) => {
            let branch = workflow_agent_branch_name(
                admitted_agent.workspace_mode,
                &admitted_agent.session_id,
                admitted_agent.branch_name.as_deref(),
            );
            let _ = store
                .mark_workflow_agent_running(
                    &admitted_agent.agent_id,
                    admitted_agent.active_turn_seq,
                    Some(&child_binding.workspace.cwd),
                    branch.as_deref(),
                    now_ms(),
                )
                .await;
            Ok(store
                .workflow_agent_by_id(&admitted_agent.agent_id)
                .await
                .ok()
                .flatten()
                .unwrap_or(admitted_agent))
        }
        Err(err) => {
            let _ = store
                .settle_workflow_agent_turn_end(SettleWorkflowAgentTurnEnd {
                    agent_id: admitted_agent.agent_id.clone(),
                    expected_turn_seq: admitted_agent.active_turn_seq,
                    turn_completed: false,
                    fallback_text: None,
                    error_message: Some(err.message.clone()),
                    now_ms: now_ms(),
                })
                .await;
            let st = Arc::clone(state);
            let ag = admitted_agent.clone();
            tokio::spawn(async move {
                let _ = cleanup_workflow_agent(&st, &ag).await;
            });
            Err(rpc_err(err.code, err.message, false))
        }
    }
}

async fn await_rpc_settlement(state: &AppState, wf: &WorkflowRecord, rpc_id: &str) -> RpcResponse {
    let Some(store) = state.store.as_ref() else {
        return rpc_err("storage_unavailable", "storage unavailable", false);
    };
    let notify = register_rpc_waiter(&wf.workflow_id, rpc_id);
    loop {
        if let Ok(Some(rcpt)) = store.workflow_rpc_receipt(&wf.workflow_id, rpc_id).await
            && rcpt.state != WorkflowRpcState::Pending
        {
            unregister_rpc_waiter(&wf.workflow_id, rpc_id);
            return replay_agent_receipt(&rcpt);
        }
        if let Ok(Some(cur_wf)) = store.get_workflow_by_id(&wf.workflow_id).await
            && !cur_wf.state.is_active()
        {
            unregister_rpc_waiter(&wf.workflow_id, rpc_id);
            return rpc_err(
                "workflow_stopped",
                "workflow terminated while awaiting agent",
                false,
            );
        }
        if now_ms() >= wf.deadline_ms {
            unregister_rpc_waiter(&wf.workflow_id, rpc_id);
            return rpc_err("workflow_expired", "workflow deadline reached", false);
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), notify.notified()).await;
    }
}

/// Dedicated trusted handler for `workflows.agent_finish` called by a workflow
/// child agent via its `Finish` tool.
pub async fn submit_agent_finish(
    state: &AppState,
    child_session_id: &str,
    turn_seq: i32,
    turn_token: &str,
    worker_epoch: Option<String>,
    result_value: &Value,
    head_commit: Option<String>,
) -> Result<Value, WorkflowError> {
    let Some(store) = state.store.as_ref() else {
        return Err(WorkflowError::new(
            "storage_unavailable",
            "storage unavailable",
        ));
    };
    let Some(agent) = store
        .workflow_agent_by_child_session(child_session_id)
        .await
        .map_err(|e| WorkflowError::new("storage_error", e.to_string()))?
    else {
        return Err(WorkflowError::new(
            "permission_denied",
            "caller session is not a workflow child agent",
        ));
    };
    if agent.active_turn_seq != turn_seq || agent.active_turn_token.as_deref() != Some(turn_token) {
        return Err(WorkflowError::new(
            "invalid_turn_token",
            "Finish turn_seq or token does not match the active workflow turn",
        ));
    }
    if agent.enable_write_tools {
        let valid_sha = head_commit
            .as_deref()
            .is_some_and(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
        if !valid_sha {
            return Err(WorkflowError::new(
                "missing_verified_head_commit",
                "writable workflow child Finish requires a verified 40-hex Git HEAD commit SHA",
            ));
        }
    }
    let schema_val: Option<Value> = agent
        .active_schema_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| WorkflowError::new("schema_corrupt", e.to_string()))?;
    let compact_json = validate_finish_value(result_value, schema_val.as_ref())
        .map_err(|msg| WorkflowError::new("schema_validation_failed", msg))?;

    match store
        .record_workflow_agent_finish(RecordWorkflowAgentFinish {
            agent_id: agent.agent_id.clone(),
            turn_seq,
            turn_token: turn_token.to_owned(),
            worker_epoch,
            finish_json: compact_json,
            head_commit,
            now_ms: now_ms(),
        })
        .await
        .map_err(|e| WorkflowError::new("storage_error", e.to_string()))?
    {
        RecordWorkflowAgentFinishOutcome::Recorded(_) => Ok(json!({
            "accepted": true,
            "agent_id": agent.agent_id,
            "turn_seq": turn_seq,
        })),
        RecordWorkflowAgentFinishOutcome::AlreadyFinished => Err(WorkflowError::new(
            "already_finished",
            "Finish was already recorded for this turn; end your turn now",
        )),
        RecordWorkflowAgentFinishOutcome::InvalidTurnOrToken => Err(WorkflowError::new(
            "invalid_turn_token",
            "Finish turn authentication failed",
        )),
        RecordWorkflowAgentFinishOutcome::AgentNotRunning => Err(WorkflowError::new(
            "agent_not_running",
            "workflow child agent is not in a running turn",
        )),
    }
}

const DURABLE_EVENT_PAGE_SIZE: i64 = 500;
const MAX_FALLBACK_TEXT_BYTES: usize = 512 * 1024;

fn is_prompt_echo_payload(payload: &Value) -> bool {
    payload.get("kind").and_then(Value::as_str) == Some("update")
        && payload
            .pointer("/update/sessionUpdate")
            .and_then(Value::as_str)
            == Some("user_message_chunk")
}

async fn find_prompt_echo_in_range(
    store: &crate::store::Store,
    session_id: &str,
    floor_seq: i64,
    up_to_seq: i64,
) -> Option<i64> {
    let mut cursor = floor_seq;
    loop {
        let rows = store
            .durable_session_events_after(session_id, cursor, DURABLE_EVENT_PAGE_SIZE)
            .await
            .ok()?;
        if rows.is_empty() {
            return None;
        }
        let count = i64::try_from(rows.len()).unwrap_or(0);
        for (seq, payload) in rows {
            if seq > up_to_seq {
                return None;
            }
            cursor = seq;
            if let Some(payload) = payload
                && is_prompt_echo_payload(&payload)
            {
                return Some(seq);
            }
        }
        if count < DURABLE_EVENT_PAGE_SIZE {
            return None;
        }
    }
}

async fn extract_durable_turn_assistant_text(
    store: &crate::store::Store,
    state: &AppState,
    session_id: &str,
    after_seq: i64,
    up_to_seq: i64,
) -> Option<String> {
    let mut chunks = Vec::new();
    let mut total_bytes = 0usize;
    let mut cursor = after_seq;
    let mut saw_durable = false;
    while let Ok(rows) = store
        .durable_session_events_after(session_id, cursor, DURABLE_EVENT_PAGE_SIZE)
        .await
    {
        if rows.is_empty() {
            break;
        }
        saw_durable = true;
        let count = i64::try_from(rows.len()).unwrap_or(0);
        let mut reached_end = false;
        for (seq, payload) in rows {
            if seq > up_to_seq {
                reached_end = true;
                break;
            }
            cursor = seq;
            let Some(payload) = payload else {
                continue;
            };
            if payload.get("kind").and_then(Value::as_str) == Some("update")
                && payload
                    .pointer("/update/sessionUpdate")
                    .and_then(Value::as_str)
                    == Some("agent_message_chunk")
                && let Some(t) = payload
                    .pointer("/update/content/text")
                    .and_then(Value::as_str)
                && total_bytes.saturating_add(t.len()) <= MAX_FALLBACK_TEXT_BYTES
            {
                total_bytes += t.len();
                chunks.push(t.to_owned());
            }
        }
        if reached_end || count < DURABLE_EVENT_PAGE_SIZE {
            break;
        }
    }
    if !chunks.is_empty() {
        return Some(chunks.concat());
    }
    if saw_durable {
        return None;
    }
    let (events, _) = state.hub.snapshot(session_id)?;
    let mut hub_chunks = Vec::new();
    for env in &events {
        let s = i64::try_from(env.seq).unwrap_or(i64::MAX);
        if s <= after_seq || s > up_to_seq {
            continue;
        }
        if let Event::Update { update } = &env.event
            && update.get("sessionUpdate").and_then(Value::as_str) == Some("agent_message_chunk")
            && let Some(t) = update.pointer("/content/text").and_then(Value::as_str)
        {
            hub_chunks.push(t.to_owned());
        }
    }
    (!hub_chunks.is_empty()).then(|| hub_chunks.concat())
}

/// Handle a durably committed `TurnEnd` on a workflow child session (called
/// strictly after `store_writer.rs` commits the event batch).
pub async fn on_child_turn_end_committed(
    state: &Arc<AppState>,
    child_session_id: &str,
    turn_end_seq: u64,
    stop_reason: &str,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(Some(agent)) = store
        .workflow_agent_by_child_session(child_session_id)
        .await
    else {
        return;
    };
    settle_agent_turn_end_from_event(state, store, &agent, turn_end_seq, stop_reason).await;
}

/// Scan durable events strictly above `active_dispatch_floor_seq` (paging across
/// arbitrarily long turns) for a `running`/`starting`/`stopping` workflow child
/// agent whose prompt echo and TurnEnd committed before a Controller crash/restart.
pub async fn recover_committed_turn_end_for_agent(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    agent: &WorkflowAgentRecord,
) {
    let floor = agent.active_dispatch_floor_seq;
    let mut echo_seq = agent.active_prompt_echo_seq.filter(|&s| s > floor);
    let mut cursor = echo_seq.unwrap_or(floor);
    loop {
        let Ok(rows) = store
            .durable_session_events_after(&agent.session_id, cursor, DURABLE_EVENT_PAGE_SIZE)
            .await
        else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        let count = i64::try_from(rows.len()).unwrap_or(0);
        for (seq, payload) in rows {
            cursor = seq;
            let Some(payload) = payload else {
                continue;
            };
            if echo_seq.is_none() && is_prompt_echo_payload(&payload) {
                let _ = store
                    .stamp_workflow_agent_prompt_echo(&agent.session_id, seq, now_ms())
                    .await;
                echo_seq = Some(seq);
                continue;
            }
            if let Some(e_seq) = echo_seq
                && seq > e_seq
                && payload.get("kind").and_then(Value::as_str) == Some("turn_end")
            {
                let stop_reason = payload
                    .get("stop_reason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn");
                let mut refreshed = agent.clone();
                refreshed.active_prompt_echo_seq = Some(e_seq);
                settle_agent_turn_end_from_event(
                    state,
                    store,
                    &refreshed,
                    u64::try_from(seq).unwrap_or(0),
                    stop_reason,
                )
                .await;
                return;
            }
        }
        if count < DURABLE_EVENT_PAGE_SIZE {
            return;
        }
    }
}

async fn settle_agent_turn_end_from_event(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    agent: &WorkflowAgentRecord,
    turn_end_seq: u64,
    stop_reason: &str,
) {
    if !matches!(
        agent.state,
        WorkflowAgentState::Starting | WorkflowAgentState::Running | WorkflowAgentState::Stopping
    ) || agent.active_dispatch_command_id.is_none()
    {
        return;
    }
    let te_seq_i64 = i64::try_from(turn_end_seq).unwrap_or(i64::MAX);
    let floor = agent.active_dispatch_floor_seq;
    if te_seq_i64 <= floor {
        return;
    }
    // Require a confirmed prompt echo strictly above the dispatch floor before
    // settling so an earlier turn's TurnEnd can never settle turn N >= 2.
    let echo_seq = match agent.active_prompt_echo_seq.filter(|&s| s > floor) {
        Some(s) => s,
        None => {
            let Some(found) =
                find_prompt_echo_in_range(store, &agent.session_id, floor, te_seq_i64).await
            else {
                return;
            };
            let _ = store
                .stamp_workflow_agent_prompt_echo(&agent.session_id, found, now_ms())
                .await;
            found
        }
    };
    if te_seq_i64 <= echo_seq {
        return;
    }
    let completed = is_completed_turn_stop_reason(stop_reason);
    let fallback_text = if completed
        && agent.active_schema_json.is_none()
        && !agent.enable_write_tools
    {
        extract_durable_turn_assistant_text(store, state, &agent.session_id, echo_seq, te_seq_i64)
            .await
    } else {
        None
    };
    let Ok(Some(settled)) = store
        .settle_workflow_agent_turn_end(SettleWorkflowAgentTurnEnd {
            agent_id: agent.agent_id.clone(),
            expected_turn_seq: agent.active_turn_seq,
            turn_completed: completed,
            fallback_text,
            error_message: (!completed)
                .then(|| format!("turn ended with stop_reason={stop_reason}")),
            now_ms: now_ms(),
        })
        .await
    else {
        return;
    };

    notify_rpc_waiter(&settled.agent.workflow_id, &settled.rpc_id);
    if let Ok(Some(wf)) = store.get_workflow_by_id(&settled.agent.workflow_id).await {
        state.hub.broadcast_workflow_updated(
            &wf.parent_session_id,
            &wf.workflow_id,
            wf.state.code(),
        );
    }
    if settled.agent.state == WorkflowAgentState::Stopping {
        let st = Arc::clone(state);
        let ag = settled.agent;
        tokio::spawn(async move {
            let _ = cleanup_workflow_agent(&st, &ag).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_wire::WorkflowAgentLaunchPolicy;
    use crate::store::subagents::SubagentDefinitionRecord;
    use crate::store::workflows::{WorkflowCleanupState, WorkflowHandoffState, WorkflowState};

    fn sample_workflow_with_defs(defs: Vec<SubagentDefinitionRecord>) -> WorkflowRecord {
        WorkflowRecord {
            workflow_id: "wf-test01".to_owned(),
            run_incarnation: "inc-1".to_owned(),
            parent_session_id: "sess-parent".to_owned(),
            owner_user_id: "user-1".to_owned(),
            provider_account_id: "acct-1".to_owned(),
            runtime_machine_id: "ovh".to_owned(),
            target_machine_id: "hawk".to_owned(),
            operation_id: "op-1".to_owned(),
            args_hash: "hash".to_owned(),
            description: "desc".to_owned(),
            cwd: "/repo".to_owned(),
            script_path: None,
            admitted_mode_rev: 1,
            plan_fence_pending: false,
            parent_cutoff_seq: 0,
            trajectory_snapshot_json: "[]".to_owned(),
            definitions_json: serde_json::to_string(&defs).unwrap(),
            clear_generation: 0,
            sync_wait_reserved: false,
            sync_wait_owner: None,
            sync_wait_lease_until_ms: None,
            handoff_state: WorkflowHandoffState::Pending,
            handoff_payload_json: None,
            state: WorkflowState::Running,
            cleanup_state: WorkflowCleanupState::Unconfirmed,
            target_cleanup_confirmed: false,
            target_purged: false,
            current_phase: None,
            exit_code: None,
            error_line: None,
            error_message: None,
            output_tail: String::new(),
            output_total_bytes: 0,
            output_truncated: false,
            deadline_ms: 1000,
            created_at_ms: 1,
            started_at_ms: Some(2),
            finished_at_ms: None,
            updated_at_ms: 2,
        }
    }

    fn validate_policy(type_name: &str, resolved: &ResolvedAgentTypePolicy) {
        let launch = WorkflowAgentLaunchPolicy {
            workflow_id: "wf-test01".to_owned(),
            agent_id: "wfag-test01".to_owned(),
            parent_session_id: "sess-parent".to_owned(),
            role: Some("Worker".to_owned()),
            type_name: type_name.to_owned(),
            enable_write_tools: resolved.enable_write_tools,
            enable_mcp_tools: resolved.enable_mcp_tools,
            system_prompt: resolved.system_prompt.clone(),
        };
        launch
            .validate()
            .expect("resolved workflow agent policy must pass WorkflowAgentLaunchPolicy::validate");
    }

    #[test]
    fn resolve_agent_type_policy_validates_all_type_workspace_combinations() {
        let defs = vec![
            SubagentDefinitionRecord {
                parent_session_id: "sess-parent".to_owned(),
                name: "writer".to_owned(),
                description: "edits files".to_owned(),
                system_prompt: "You edit files.".to_owned(),
                enable_write_tools: true,
                enable_mcp_tools: true,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            SubagentDefinitionRecord {
                parent_session_id: "sess-parent".to_owned(),
                name: "reader-mcp".to_owned(),
                description: "reads with mcp".to_owned(),
                system_prompt: "You read.".to_owned(),
                enable_write_tools: false,
                enable_mcp_tools: true,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
        ];
        let wf = sample_workflow_with_defs(defs);

        // Default agent(prompt): type="self", workspace="inherit" -> read-only, MCP disabled, valid!
        let self_inherit =
            resolve_agent_type_policy(&wf, "self", WorkflowAgentWorkspaceMode::Inherit).unwrap();
        assert!(!self_inherit.enable_write_tools);
        assert!(!self_inherit.enable_mcp_tools);
        validate_policy("self", &self_inherit);

        // Writable "self" on share and branch -> writes + MCP enabled, valid!
        for mode in [
            WorkflowAgentWorkspaceMode::Share,
            WorkflowAgentWorkspaceMode::Branch,
        ] {
            let p = resolve_agent_type_policy(&wf, "self", mode).unwrap();
            assert!(p.enable_write_tools);
            assert!(p.enable_mcp_tools);
            validate_policy("self", &p);
        }

        // Built-in "research" on every workspace mode -> read-only, no MCP, valid!
        for mode in [
            WorkflowAgentWorkspaceMode::Inherit,
            WorkflowAgentWorkspaceMode::Share,
            WorkflowAgentWorkspaceMode::Branch,
        ] {
            let p = resolve_agent_type_policy(&wf, "research", mode).unwrap();
            assert!(!p.enable_write_tools);
            assert!(!p.enable_mcp_tools);
            validate_policy("research", &p);
        }

        // Writable custom type on inherit MUST be refused with invalid_workspace_policy.
        let err = resolve_agent_type_policy(&wf, "writer", WorkflowAgentWorkspaceMode::Inherit)
            .unwrap_err();
        assert_eq!(err.0, "invalid_workspace_policy");

        // Writable custom type on share/branch passes with writes + MCP + system_prompt.
        for mode in [
            WorkflowAgentWorkspaceMode::Share,
            WorkflowAgentWorkspaceMode::Branch,
        ] {
            let p = resolve_agent_type_policy(&wf, "writer", mode).unwrap();
            assert!(p.enable_write_tools);
            assert!(p.enable_mcp_tools);
            assert_eq!(p.system_prompt.as_deref(), Some("You edit files."));
            validate_policy("writer", &p);
        }

        // Read-only custom type clears MCP across inherit, share, and branch so
        // WorkflowAgentLaunchPolicy::validate always passes.
        for mode in [
            WorkflowAgentWorkspaceMode::Inherit,
            WorkflowAgentWorkspaceMode::Share,
            WorkflowAgentWorkspaceMode::Branch,
        ] {
            let ro = resolve_agent_type_policy(&wf, "reader-mcp", mode).unwrap();
            assert!(!ro.enable_write_tools);
            assert!(!ro.enable_mcp_tools);
            validate_policy("reader-mcp", &ro);
        }

        // Unknown custom type fails closed.
        let unknown =
            resolve_agent_type_policy(&wf, "nonexistent", WorkflowAgentWorkspaceMode::Inherit)
                .unwrap_err();
        assert_eq!(unknown.0, "unknown_agent_type");
    }
}

#[cfg(test)]
mod owner_policy_tests {
    use super::*;
    use crate::server::agents::tests_support::deny_parent;
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse;

    #[tokio::test]
    async fn a_running_workflow_cannot_spawn_a_fresh_agent_on_a_denied_account() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (_, parent) = deny_parent(state, "wf-parent").await;
        let denied = refuse_new_agent(state, &parent).await.unwrap_err();
        assert!(matches!(
            denied,
            RpcResponse::Error { ref code, .. } if code == "agent_initiated_use_denied"
        ));
        // Switching the owner policy applies to the very next fresh agent.
        let info = state.hub.session_info(&parent).unwrap().meta;
        let db = state.store.as_ref().unwrap();
        let revision = db
            .provider_accounts(&info.owner_user_id.clone().unwrap())
            .await
            .unwrap()
            .revision;
        crate::server::provider_accounts::update_value(
            &state.accounts,
            info.owner_user_id.as_deref().unwrap(),
            "wf-allow",
            &crate::store::provider_accounts::Mutation {
                expected_revision: revision,
                change: crate::store::provider_accounts::Change::SetAgentInitiatedUse {
                    id: info.provider_account_id.clone(),
                    value: AgentInitiatedUse::Allow,
                },
            },
        )
        .await
        .unwrap();
        assert!(refuse_new_agent(state, &parent).await.is_ok());
    }

    #[test]
    fn workflow_agent_branch_name_creates_canonical_and_preserves_legacy() {
        assert_eq!(
            workflow_agent_branch_name(WorkflowAgentWorkspaceMode::Inherit, "sess-1", None),
            None
        );
        assert_eq!(
            workflow_agent_branch_name(WorkflowAgentWorkspaceMode::Share, "sess-1", None),
            Some("matrix/sess-1".to_owned())
        );
        assert_eq!(
            workflow_agent_branch_name(WorkflowAgentWorkspaceMode::Branch, "sess-1", None),
            Some("matrix/sess-1".to_owned())
        );
        let legacy = format!("{LEGACY_SESSION_BRANCH_PREFIX}sess-1");
        assert_eq!(
            workflow_agent_branch_name(
                WorkflowAgentWorkspaceMode::Branch,
                "sess-1",
                Some(legacy.as_str()),
            ),
            Some(legacy)
        );
        assert_eq!(
            workflow_agent_branch_name(
                WorkflowAgentWorkspaceMode::Share,
                "sess-1",
                Some("matrix/sess-1"),
            ),
            Some("matrix/sess-1".to_owned())
        );
    }
}
