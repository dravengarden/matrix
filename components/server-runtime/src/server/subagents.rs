//! Controller-owned durable Tier B Antigravity subagents coordinator
//! (`docs/antigravity-m3-complete-subagents.md` §5).
//!
//! Tier B subagents are first-class Cowboy sessions (`system: false`, tagged
//! with `subagent_parent_id` + trusted `subagent_policy`) that run in isolated
//! Git worktrees prepared solely by `execution::sessions::schedule`.

mod cancel;
pub mod reconcile;
#[cfg(feature = "test-support")]
pub use cancel::plan_mode_stop_requests;
pub use cancel::{stop_subagent_turn, stop_write_subagents_on_plan_mode};

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::acp::AgentCommand;
use crate::agent_model::{Event, Status};
use crate::core::{Hub, SessionMeta, SessionOrigin};
use crate::execution_environment::{ExecutionBinding, PreparationV1};
use crate::machine_protocol::execution::{Action, Request, Response};
use crate::machine_protocol::{
    FORK_WORKSPACE_MODE_PROTOCOL_VERSION, MachineWorkspace, SUBAGENT_LAUNCH_POLICY_PROTOCOL_VERSION,
};
use crate::runtime_wire::{SubagentLaunchPolicy, SwarmLaunchPolicy};
use crate::store::subagents::{
    AdmitSubagentStart, AdmitSubagentStartOutcome, AdmitSubagentTurn, AdmitSubagentTurnOutcome,
    SubagentDefinitionRecord, SubagentSessionRecord, SubagentState, SubagentStopTarget,
    SubagentTurnState, SubagentWorkspaceMode, UpsertSubagentDefinition,
    UpsertSubagentDefinitionOutcome, completion_id_for_subagent_turn,
};
use crate::store::{NoticeDeliveryState, session_fence as fence};
use crate::supervisor::SessionOwner;
pub const SUBAGENT_UPDATE: &str = "cowboy_subagent";

use super::AppState;

/// Wire incarnation marking Controller-projected durable Tier B rows.
pub const DURABLE_SUBAGENT_INCARNATION: &str = "durable-subagent-v1";
/// Maximum Controller-side long-poll duration for `subagents.start`/`send`/`read`.
pub const MAX_SUBAGENT_READ_WAIT_SECS: u64 = 30;
/// Maximum wait for `execution::sessions` to finish `Action::Prepare`.
const PREPARE_OBSERVE_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(200);
const MAX_SUBAGENT_PROMPT_BYTES: usize = 65_536;
const MAX_SYSTEM_PROMPT_BYTES: usize = 32_768;
const MAX_DESCRIPTION_BYTES: usize = 512;
const MAX_ROLE_BYTES: usize = 80;

const RESERVED_TYPE_NAMES: &[&str] = &["self", "research"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentError {
    pub code: &'static str,
    pub message: String,
}

impl SubagentError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DefineSubagentRequest {
    pub name: String,
    pub description: String,
    pub system_prompt: String,
    #[serde(default)]
    pub enable_write_tools: bool,
    #[serde(default)]
    pub enable_mcp_tools: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartSubagentRequest {
    pub prompt: String,
    #[serde(default)]
    pub type_name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    pub workspace: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub wait_seconds: Option<u64>,
    /// Set by the host only: the child is this swarm member's worker.
    #[serde(skip)]
    pub swarm: Option<SwarmLaunchPolicy>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SendSubagentRequest {
    pub subagent_id: String,
    pub message: String,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub wait_seconds: Option<u64>,
    /// Set by the host only: the swarm counted this prompt.
    #[serde(skip)]
    pub for_swarm: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubagentView {
    pub subagent_id: String,
    pub child_session_id: String,
    pub type_name: String,
    pub role: String,
    pub tier: &'static str,
    pub state: SubagentState,
    pub workspace: SubagentWorkspaceMode,
    pub workspace_path: String,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub turns: i64,
    pub active_turn_seq: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_state: Option<SubagentTurnState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_target: Option<SubagentStopTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_state: Option<String>,
    pub report: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl SubagentView {
    #[must_use]
    pub fn from_record(rec: &SubagentSessionRecord) -> Self {
        Self {
            subagent_id: rec.subagent_id.clone(),
            child_session_id: rec.child_session_id.clone(),
            type_name: rec.type_name.clone(),
            role: rec.role.clone(),
            tier: "durable",
            state: rec.state,
            workspace: rec.workspace_mode,
            workspace_path: rec.workspace_path.clone(),
            branch: rec.branch_name.clone(),
            model: rec.model.clone(),
            enable_write_tools: rec.enable_write_tools,
            enable_mcp_tools: rec.enable_mcp_tools,
            turns: rec.turn_count,
            active_turn_seq: rec.active_turn_seq,
            turn_state: None,
            stop_target: None,
            cancel_state: None,
            report: rec.last_report.clone(),
            error: rec.last_error.clone(),
            created_at_ms: rec.created_at_ms,
            updated_at_ms: rec.updated_at_ms,
        }
    }
}

pub async fn subagent_view(
    store: &crate::store::Store,
    rec: &SubagentSessionRecord,
) -> anyhow::Result<SubagentView> {
    let mut view = SubagentView::from_record(rec);
    if let Some(turn) = store
        .subagent_turn(&rec.subagent_id, rec.active_turn_seq)
        .await?
    {
        if turn.state == SubagentTurnState::Running && rec.state == SubagentState::Running {
            view.stop_target = turn.stop_target();
        }
        view.cancel_state = turn.cancel_state;
        view.turn_state = Some(turn.state);
        view.report = turn.report;
        view.error = turn.error;
    }
    Ok(view)
}

pub(crate) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn valid_type_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 48
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

pub(crate) fn confirmed_session_mode(hub: &Hub, session_id: &str) -> Option<String> {
    if hub.config_option_change_pending(session_id, "mode") {
        return None;
    }
    hub.persisted_config_options(session_id)?
        .as_array()?
        .iter()
        .find(|opt| opt.get("id").and_then(serde_json::Value::as_str) == Some("mode"))
        .and_then(|opt| opt.get("currentValue").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
}

fn is_unrestricted_mode(provider: &str, mode: Option<&str>) -> bool {
    let Some(mode) = mode else {
        return false;
    };
    if mode.eq_ignore_ascii_case("plan") {
        return false;
    }
    if provider == "antigravity" {
        mode == "default"
    } else {
        matches!(
            mode,
            "default" | "agent-full-access" | "bypassPermissions" | "yolo" | "always-approve"
        )
    }
}

/// Returns `true` iff `parent_session_id` satisfies all prerequisites for
/// Tier B isolated-worktree subagents (`agent_api::status` advertisement).
#[must_use]
pub fn parent_supports_subagent_worktrees(state: &AppState, parent_session_id: &str) -> bool {
    let Some(info) = state.hub.session_info(parent_session_id) else {
        return false;
    };
    if info.meta.closing
        || info.meta.trashed_at_ms.is_some()
        || info.meta.is_orchestrated_child()
        || state.hub.is_managed_child(parent_session_id)
    {
        return false;
    }
    let Some(binding) = info
        .meta
        .execution_binding
        .as_ref()
        .and_then(|b| b.decode().ok())
    else {
        return false;
    };
    if binding.managed.is_some() || !binding.workspace.is_isolated_for(parent_session_id) {
        return false;
    }
    state.machine_control.machine_supports(
        &binding.environment.machine_id,
        FORK_WORKSPACE_MODE_PROTOCOL_VERSION,
    ) && state.machine_control.machine_supports(
        &info.meta.machine_id,
        SUBAGENT_LAUNCH_POLICY_PROTOCOL_VERSION,
    )
}

/// Persist or update a custom subagent type definition for `parent_session_id`.
pub async fn define_subagent(
    state: &Arc<AppState>,
    parent_session_id: &str,
    req: DefineSubagentRequest,
) -> Result<SubagentDefinitionRecord, SubagentError> {
    if state.hub.is_orchestrated_child(parent_session_id)
        || state.hub.is_managed_child(parent_session_id)
    {
        return Err(SubagentError::new(
            "nested_subagent_forbidden",
            "subagent and managed child sessions cannot define subagents",
        ));
    }
    if !valid_type_name(&req.name) {
        return Err(SubagentError::new(
            "invalid_argument",
            "name must match ^[a-z][a-z0-9_-]{0,47}$",
        ));
    }
    if RESERVED_TYPE_NAMES.contains(&req.name.as_str()) {
        return Err(SubagentError::new(
            "reserved_type_name",
            format!("subagent type {:?} is built-in and immutable", req.name),
        ));
    }
    if req.description.trim().is_empty() || req.description.len() > MAX_DESCRIPTION_BYTES {
        return Err(SubagentError::new(
            "invalid_argument",
            "description must be 1..512 bytes",
        ));
    }
    if req.system_prompt.trim().is_empty() || req.system_prompt.len() > MAX_SYSTEM_PROMPT_BYTES {
        return Err(SubagentError::new(
            "invalid_argument",
            "system_prompt must be 1..32768 bytes",
        ));
    }
    let Some(store) = state.store.as_ref() else {
        return Err(SubagentError::new(
            "storage_unavailable",
            "durable storage unavailable",
        ));
    };
    match store
        .upsert_subagent_definition(UpsertSubagentDefinition {
            parent_session_id: parent_session_id.to_owned(),
            name: req.name,
            description: req.description,
            system_prompt: req.system_prompt,
            enable_write_tools: req.enable_write_tools,
            enable_mcp_tools: req.enable_mcp_tools,
            now_ms: now_ms(),
        })
        .await
    {
        Ok(UpsertSubagentDefinitionOutcome::Saved(rec)) => Ok(rec),
        Ok(UpsertSubagentDefinitionOutcome::CapacityExceeded) => Err(SubagentError::new(
            "definition_capacity",
            "maximum of 32 custom subagent definitions per session reached",
        )),
        Err(error) => Err(SubagentError::new("storage_error", error.to_string())),
    }
}

struct ResolvedType {
    name: String,
    system_prompt: String,
    enable_write_tools: bool,
    enable_mcp_tools: bool,
}

async fn resolve_type(
    state: &AppState,
    parent_session_id: &str,
    type_name: Option<&str>,
) -> Result<ResolvedType, SubagentError> {
    let name = type_name.unwrap_or("self");
    match name {
        "self" => Ok(ResolvedType {
            name: "self".to_owned(),
            system_prompt: String::new(),
            enable_write_tools: true,
            enable_mcp_tools: true,
        }),
        "research" => Ok(ResolvedType {
            name: "research".to_owned(),
            system_prompt: "You are a read-only codebase research subagent. Inspect files and report findings concisely with exact paths and line references.".to_owned(),
            enable_write_tools: false,
            enable_mcp_tools: false,
        }),
        custom => {
            let Some(store) = state.store.as_ref() else {
                return Err(SubagentError::new("storage_unavailable", "durable storage unavailable"));
            };
            let Some(def) = store
                .get_subagent_definition(parent_session_id, custom)
                .await
                .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
            else {
                return Err(SubagentError::new(
                    "unknown_subagent_type",
                    format!("unknown subagent type {custom:?}"),
                ));
            };
            Ok(ResolvedType {
                name: def.name,
                system_prompt: def.system_prompt,
                enable_write_tools: def.enable_write_tools,
                enable_mcp_tools: def.enable_mcp_tools,
            })
        }
    }
}

/// Emit a Controller-projected `SUBAGENT_UPDATE` (`cowboy_subagent`) onto the
/// parent session so Web/iOS render Tier B children natively in `SubagentCard`.
pub async fn emit_parent_subagent_update(
    state: &AppState,
    rec: &SubagentSessionRecord,
    terminal_seq: Option<u64>,
) {
    let turn = match &state.store {
        Some(store) => store
            .subagent_turn(&rec.subagent_id, rec.active_turn_seq)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let stopping = turn
        .as_ref()
        .and_then(|t| t.cancel_state.as_deref())
        .is_some_and(|status| matches!(status, "requested" | "queued" | "accepted"));
    let ui_state = match (rec.state, turn.as_ref().map(|turn| turn.state)) {
        (SubagentState::Killed, _) => "killed",
        (SubagentState::Stopping, _) => "stopping",
        (SubagentState::Failed, _) | (_, Some(SubagentTurnState::Failed)) => "failed",
        (_, Some(SubagentTurnState::Stopped)) => "stopped",
        (SubagentState::Idle, _) | (_, Some(SubagentTurnState::Completed)) => "idle",
        (SubagentState::Running, _) if stopping => "stopping",
        (SubagentState::Starting | SubagentState::Running, _) => "running",
    };
    let stop_target = turn.as_ref().and_then(|turn| turn.stop_target());
    let cancellable = ui_state == "running" && stop_target.is_some();
    let mut update = json!({
        "sessionUpdate": SUBAGENT_UPDATE,
        "sessionId": rec.subagent_id,
        "incarnation": DURABLE_SUBAGENT_INCARNATION,
        "revision": rec.snapshot_revision,
        "title": rec.role,
        "role": rec.role,
        "typeName": rec.type_name,
        "tier": "durable",
        "workspaceMode": rec.workspace_mode.as_str(),
        "workspacePath": rec.workspace_path,
        "state": ui_state,
        "cancellable": cancellable,
        "turns": rec.turn_count,
        "turnSeq": rec.active_turn_seq,
        "childSessionId": rec.child_session_id,
        "deliveryWorkerEpoch": stop_target.as_ref().map(|target| &target.delivery_worker_epoch),
        "deliveryTurnId": stop_target.as_ref().map(|target| &target.delivery_turn_id),
    });
    if let Some(seq) = terminal_seq {
        update["terminalSeq"] = json!(seq);
    }
    if let Some(turn) = &turn {
        update["result"] = json!(turn.report);
        update["error"] = json!(turn.error);
    }
    state
        .hub
        .push(&rec.parent_session_id, Event::Update { update });
}

fn build_turn_1_prompt(
    resolved: &ResolvedType,
    role: &str,
    workspace_mode: SubagentWorkspaceMode,
    workspace_path: &str,
    branch_name: Option<&str>,
    prompt: &str,
) -> String {
    let mut out = String::from("<cowboy_subagent_role>\n");
    out.push_str(&format!("Role: {role}\nType: {}\n", resolved.name));
    out.push_str(&format!(
        "Workspace mode: {} (isolated worktree at {workspace_path})\n",
        workspace_mode.as_str()
    ));
    if let Some(branch) = branch_name {
        out.push_str(&format!("Git branch: {branch}\n"));
    }
    if !resolved.enable_write_tools {
        out.push_str("Permissions: STRICT READ-ONLY (no file edits or shell mutations).\n");
    }
    if !resolved.system_prompt.is_empty() {
        out.push_str("\nRole instructions:\n");
        out.push_str(&resolved.system_prompt);
        out.push('\n');
    }
    out.push_str("</cowboy_subagent_role>\n\n");
    out.push_str(prompt);
    out
}

fn map_start_outcome(
    outcome: AdmitSubagentStartOutcome,
) -> Result<Result<SubagentSessionRecord, SubagentSessionRecord>, SubagentError> {
    match outcome {
        AdmitSubagentStartOutcome::Admitted(rec) => Ok(Ok(*rec)),
        AdmitSubagentStartOutcome::Replayed(existing) => Ok(Err(*existing)),
        AdmitSubagentStartOutcome::OperationConflict => Err(SubagentError::new(
            "operation_conflict",
            "operation id used with different arguments",
        )),
        AdmitSubagentStartOutcome::AccountUnavailable => Err(SubagentError::new(
            "account_unavailable",
            "provider account is disabled, suspended, or revoking",
        )),
        AdmitSubagentStartOutcome::ParentHasMoved => {
            Err(SubagentError::new(fence::HAS_MOVED, fence::NO_NEW_WORK))
        }
        AdmitSubagentStartOutcome::ParentActiveLimit => Err(SubagentError::new(
            "parent_active_limit",
            "maximum 4 active durable subagents per parent reached",
        )),
        AdmitSubagentStartOutcome::ParentTotalLimit => Err(SubagentError::new(
            "parent_total_limit",
            "maximum 16 non-killed durable subagents per parent reached",
        )),
        AdmitSubagentStartOutcome::MachineActiveLimit => Err(SubagentError::new(
            "machine_active_limit",
            "maximum 8 active durable subagents on runtime Machine reached",
        )),
        AdmitSubagentStartOutcome::MachineTotalLimit => Err(SubagentError::new(
            "machine_total_limit",
            "maximum 32 non-killed durable subagents on runtime Machine reached",
        )),
    }
}

fn validate_start_request(
    state: &AppState,
    parent_session_id: &str,
    req: &StartSubagentRequest,
) -> Result<
    (
        SubagentWorkspaceMode,
        SessionMeta,
        cowboy::execution_environment::BindingV1,
    ),
    SubagentError,
> {
    if req.prompt.trim().is_empty() || req.prompt.len() > MAX_SUBAGENT_PROMPT_BYTES {
        return Err(SubagentError::new(
            "invalid_argument",
            "prompt must be 1..65536 bytes",
        ));
    }
    let workspace_mode = SubagentWorkspaceMode::parse(&req.workspace).map_err(|_| {
        SubagentError::new(
            "invalid_workspace",
            "durable subagents require workspace \"share\" or \"branch\"",
        )
    })?;
    if req.background && req.wait_seconds.unwrap_or(0) > 0 {
        return Err(SubagentError::new(
            "invalid_argument",
            "background: true cannot be combined with wait_seconds > 0",
        ));
    }
    if !parent_supports_subagent_worktrees(state, parent_session_id) {
        return Err(SubagentError::new(
            "subagent_worktrees_unavailable",
            "durable worktree subagents require an isolated Git workspace on target Machine >= 54 and runtime Machine >= 58",
        ));
    }
    let parent_meta = state
        .hub
        .session_info(parent_session_id)
        .ok_or_else(|| SubagentError::new("session_not_found", "parent session not found"))?
        .meta;
    if !is_unrestricted_mode(
        &parent_meta.provider,
        confirmed_session_mode(&state.hub, parent_session_id).as_deref(),
    ) {
        return Err(SubagentError::new(
            "mode_restricted",
            "durable subagents require an unrestricted confirmed parent mode (not plan mode)",
        ));
    }
    let parent_binding = parent_meta
        .execution_binding
        .as_ref()
        .and_then(|b| b.decode().ok())
        .ok_or_else(|| {
            SubagentError::new(
                "subagent_worktrees_unavailable",
                "missing execution binding",
            )
        })?;
    Ok((workspace_mode, parent_meta, parent_binding))
}

fn collect_option_values<'a>(items: &'a [serde_json::Value], out: &mut Vec<&'a str>) {
    for item in items {
        if let Some(value) = item.get("value").and_then(|v| v.as_str()) {
            out.push(value);
        }
        if let Some(nested) = item.get("options").and_then(|v| v.as_array()) {
            collect_option_values(nested, out);
        }
    }
}

pub(super) fn validate_requested_model(
    hub: &Hub,
    parent_session_id: &str,
    model: Option<&str>,
) -> Result<Option<String>, SubagentError> {
    let Some(raw) = model else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(SubagentError::new(
            "invalid_model",
            "model must be a non-empty string up to 128 bytes",
        ));
    }
    let Some(options) = hub.config_options(parent_session_id) else {
        return Err(SubagentError::new(
            "model_options_unavailable",
            "parent session has no advertised model options yet; omit model or retry once options load",
        ));
    };
    let mut allowed = Vec::new();
    if let Some(arr) = options.as_array()
        && let Some(model_opt) = arr.iter().find(|opt| {
            opt.get("id").and_then(|v| v.as_str()) == Some("model")
                || opt.get("category").and_then(|v| v.as_str()) == Some("model")
        })
        && let Some(choices) = model_opt.get("options").and_then(|v| v.as_array())
    {
        collect_option_values(choices, &mut allowed);
    }
    if allowed.is_empty() {
        return Err(SubagentError::new(
            "model_options_unavailable",
            "parent session has no advertised model choices yet; omit model or retry once options load",
        ));
    }
    if !allowed.contains(&trimmed) {
        return Err(SubagentError::new(
            "invalid_model",
            format!("model {trimmed:?} is not advertised for this session"),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Children run on the parent's Account: owner-started only unless allowed. A
/// retry of an operation that already exists replays its receipt instead, so
/// the policy is judged only for a genuinely new child.
async fn refuse_new_child(
    state: &AppState,
    parent_session_id: &str,
    operation_id: &str,
) -> Result<(), SubagentError> {
    if let Some(store) = state.store.as_ref()
        && store
            .subagent_operation_exists(parent_session_id, operation_id)
            .await
            .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
    {
        return Ok(());
    }
    crate::server::agents::initiated::child_of_allowed(state, parent_session_id)
        .await
        .map_err(|refusal| SubagentError::new(refusal.code, refusal.message()))
}

/// Start a durable Tier B subagent (`workspace: "share" | "branch"`).
pub async fn start_subagent(
    state: &Arc<AppState>,
    parent_session_id: &str,
    operation_id: &str,
    req: StartSubagentRequest,
) -> Result<(SubagentView, bool), SubagentError> {
    refuse_new_child(state, parent_session_id, operation_id).await?;
    let (workspace_mode, parent_meta, parent_binding) =
        validate_start_request(state, parent_session_id, &req)?;
    refuse_serialized_subagent(state, &parent_meta)?;
    let validated_model =
        validate_requested_model(&state.hub, parent_session_id, req.model.as_deref())?;
    let resolved = match &req.swarm {
        Some(policy) => ResolvedType {
            name: "swarm".to_owned(),
            system_prompt: String::new(),
            enable_write_tools: policy.enable_write_tools,
            enable_mcp_tools: policy.enable_mcp_tools,
        },
        None => resolve_type(state, parent_session_id, req.type_name.as_deref()).await?,
    };
    let role: String = req
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&resolved.name)
        .chars()
        .take(MAX_ROLE_BYTES)
        .collect();
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SubagentError::new("storage_unavailable", "durable storage unavailable"))?;
    let clear_gen = store
        .session_widget_generation(parent_session_id)
        .await
        .unwrap_or(0);
    let args_hash = crate::managed_calls::canonical_digest(&json!({
        "prompt": req.prompt, "type_name": resolved.name, "role": role,
        "workspace": workspace_mode.as_str(), "model": validated_model, "background": req.background,
    }));
    let outcome = store
        .admit_subagent_start(AdmitSubagentStart {
            subagent_id: cowboy::model::short_id::mint_m("sub"),
            parent_session_id: parent_session_id.to_owned(),
            child_session_id: state.supervisor.reserve_session_id(),
            operation_id: operation_id.to_owned(),
            args_hash,
            owner_user_id: parent_meta
                .owner_user_id
                .clone()
                .unwrap_or_else(|| "system".to_owned()),
            provider_account_id: parent_meta.provider_account_id.as_str().to_owned(),
            runtime_machine_id: parent_meta.machine_id.clone(),
            target_machine_id: parent_binding.environment.machine_id.clone(),
            type_name: resolved.name.clone(),
            role,
            workspace_mode,
            model: validated_model,
            enable_write_tools: resolved.enable_write_tools,
            enable_mcp_tools: resolved.enable_mcp_tools,
            prompt_preview: req.prompt.clone(),
            clear_generation: clear_gen,
            now_ms: now_ms(),
        })
        .await
        .map_err(|e| SubagentError::new("storage_error", e.to_string()))?;
    let admitted = match map_start_outcome(outcome)? {
        Ok(rec) => rec,
        Err(replayed) => return Ok((SubagentView::from_record(&replayed), true)),
    };

    // Hold an in-process start lease across preparation, CAS to `running`, and
    // Turn-1 submission so concurrent kill/Clear/revocation/reconciler sweeps
    // cannot prematurely confirm cleanup or settle Turn 1 before prompt enqueue.
    let start_lease = state
        .hub
        .acquire_subagent_start_lease(&admitted.child_session_id);

    // Prepare child runtime & PreparationV1, letting execution::sessions be the sole Action::Prepare driver.
    let prepared_binding = match prepare_child_session(
        state,
        &parent_meta,
        &parent_binding,
        &admitted,
        req.swarm.as_ref(),
    )
    .await
    {
        Ok(binding) => binding,
        Err(err) => {
            reconcile::cleanup_aborted_start(
                state,
                &admitted.subagent_id,
                &admitted.child_session_id,
                &err.message,
            )
            .await;
            drop(start_lease);
            return Err(err);
        }
    };

    let Some(running) = store
        .mark_subagent_running(
            &admitted.subagent_id,
            1,
            Some(&prepared_binding.workspace.cwd),
            None,
            now_ms(),
        )
        .await
        .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
    else {
        reconcile::cleanup_aborted_start(
            state,
            &admitted.subagent_id,
            &admitted.child_session_id,
            "subagent was stopped before launch completed",
        )
        .await;
        drop(start_lease);
        return Err(SubagentError::new(
            "subagent_aborted",
            "subagent was stopped before launch completed",
        ));
    };

    emit_parent_subagent_update(state, &running, None).await;

    let full_prompt = build_turn_1_prompt(
        &resolved,
        &running.role,
        workspace_mode,
        &running.workspace_path,
        running.branch_name.as_deref(),
        &req.prompt,
    );
    state.hub.submit_automatic(
        &running.child_session_id,
        full_prompt,
        format!("subagent-turn:{}:1", running.subagent_id),
        "subagent_turn",
    );
    drop(start_lease);

    let wait = req.wait_seconds.filter(|_| !req.background);
    Ok((view_after_wait(state, running, 1, wait).await?, false))
}

fn persist_child_context(
    state: &AppState,
    parent_id: &str,
    child_session_id: &str,
    mode: SubagentWorkspaceMode,
) {
    let ctx = crate::session_context::Context {
        workspace_base: Some(parent_id.to_owned()),
        workspace_include_uncommitted: Some(mode == SubagentWorkspaceMode::Branch),
        ..Default::default()
    };
    if let Ok(val) = serde_json::to_value(&ctx) {
        state.hub.set_setting(
            format!(
                "{}{}",
                cowboy::core::settings_keys::SESSION_CONTEXT_PREFIX,
                child_session_id
            ),
            val,
        );
    }
}

async fn prepare_child_session(
    state: &Arc<AppState>,
    parent_meta: &SessionMeta,
    parent_binding: &crate::execution_environment::BindingV1,
    admitted: &SubagentSessionRecord,
    swarm: Option<&SwarmLaunchPolicy>,
) -> Result<crate::execution_environment::BindingV1, SubagentError> {
    let Response::RuntimePrepared { runtime: location } = state
        .machine_control
        .execution_request(
            &parent_meta.machine_id,
            Request {
                service_id: state.service_id.clone(),
                machine_id: parent_meta.machine_id.clone(),
                action: Action::PrepareRuntime {
                    session_id: admitted.child_session_id.clone(),
                },
            },
        )
        .await
        .map_err(|e| SubagentError::new("runtime_prepare_failed", e))?
    else {
        return Err(SubagentError::new(
            "runtime_prepare_failed",
            "runtime Machine could not prepare private subagent entry",
        ));
    };

    let intent = PreparationV1 {
        schema: 1,
        phase: "preparing".to_owned(),
        runtime: location,
        machine_id: parent_binding.environment.machine_id.clone(),
        workspace_id: parent_binding.workspace.id.clone(),
        source_path: parent_binding.workspace.source_path.clone(),
        executor_digest: parent_binding.environment.executor_digest.clone(),
    };
    intent
        .validate()
        .map_err(|e| SubagentError::new("invalid_preparation", e))?;
    let prep_binding = ExecutionBinding::from_record(
        serde_json::to_value(&intent)
            .map_err(|e| SubagentError::new("invalid_preparation", e.to_string()))?,
    );

    // Persist workspace_base + workspace_include_uncommitted BEFORE registering child
    // so execution::sessions::prepare() is the sole driver of Action::Prepare.
    persist_child_context(
        state,
        &parent_meta.id,
        &admitted.child_session_id,
        admitted.workspace_mode,
    );

    if let Some(policy) = swarm {
        // Before registration, so that no viewer sees it as a root session.
        state
            .hub
            .set_swarm_identity(&admitted.child_session_id, policy.clone());
    }

    let ws_ref = MachineWorkspace {
        id: parent_binding.workspace.id.clone(),
        display_name: parent_meta
            .workspace_name
            .clone()
            .unwrap_or_else(|| parent_binding.workspace.id.clone()),
        canonical_path: parent_binding.workspace.source_path.clone(),
    };
    let owner = parent_meta
        .owner_user_id
        .as_deref()
        .map(|user_id| SessionOwner {
            user_id,
            username: parent_meta.owner_username.as_deref(),
        });
    let registration = state
        .supervisor
        .prepare_session_on_with_id(
            &admitted.child_session_id,
            &parent_meta.provider,
            Some(intent.runtime.cwd.clone()),
            SessionOrigin::Api,
            false,
            crate::supervisor::SessionPlacement {
                machine_id: &parent_meta.machine_id,
                workspace: Some(&ws_ref),
                execution_binding: Some(&prep_binding),
            },
            crate::supervisor::ProviderGeneration {
                account_id: Some(&parent_meta.provider_account_id),
                version: &parent_meta.provider_version,
                digest: &parent_meta.provider_generation_digest,
                auth_generation: parent_meta.provider_auth_generation,
                behavior: parent_meta.provider_behavior.as_ref(),
            },
            owner,
        )
        .map_err(|e| SubagentError::new("child_registration_failed", e))?;

    Box::pin(crate::server::agents::policy::register_child(
        state,
        registration,
        parent_meta,
    ))
    .await
    .map_err(|e| SubagentError::new("child_registration_failed", e))?;

    let policy = SubagentLaunchPolicy {
        parent_session_id: parent_meta.id.clone(),
        enable_write_tools: admitted.enable_write_tools,
        enable_mcp_tools: admitted.enable_mcp_tools,
    };
    if swarm.is_none() {
        state
            .hub
            .set_subagent_identity(&admitted.child_session_id, parent_meta.id.clone(), policy);
    }

    if let Some(model) = admitted.model.as_deref().filter(|m| !m.trim().is_empty()) {
        state
            .hub
            .set_config_preference(
                &admitted.child_session_id,
                "model".to_owned(),
                serde_json::Value::String(model.to_owned()),
            )
            .map_err(|e| SubagentError::new("invalid_model", e))?;
    }

    // Re-check durable row state AFTER child registration and BEFORE scheduling
    // Action::Prepare so a concurrent kill/Clear/revocation aborts cleanly.
    if let Some(store) = state.store.as_ref() {
        let still_starting = store
            .subagent_session(&parent_meta.id, &admitted.subagent_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|rec| rec.state == SubagentState::Starting);
        if !still_starting {
            return Err(SubagentError::new(
                "subagent_aborted",
                "subagent was stopped before workspace preparation",
            ));
        }
    }

    super::execution::sessions::schedule(state, &admitted.child_session_id);
    observe_child_preparation(state, &admitted.child_session_id).await
}

async fn observe_child_preparation(
    state: &Arc<AppState>,
    child_session_id: &str,
) -> Result<crate::execution_environment::BindingV1, SubagentError> {
    // Observe execution::sessions finalizing BindingV1 or failing permanently.
    let deadline = Instant::now() + PREPARE_OBSERVE_TIMEOUT;
    loop {
        if let Some(info) = state.hub.session_info(child_session_id) {
            if let Some(binding) = info
                .meta
                .execution_binding
                .as_ref()
                .and_then(|b| b.decode().ok())
            {
                return Ok(binding);
            }
            if info.meta.status == Status::Crashed {
                return Err(SubagentError::new(
                    "workspace_prepare_failed",
                    "subagent workspace preparation failed",
                ));
            }
        } else {
            return Err(SubagentError::new(
                "workspace_prepare_failed",
                "subagent child session removed during preparation",
            ));
        }
        if Instant::now() >= deadline {
            return Err(SubagentError::new(
                "workspace_prepare_timeout",
                "timed out waiting for subagent worktree preparation",
            ));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Send a follow-up prompt to an `idle` Tier B durable subagent.
pub async fn send_subagent_message(
    state: &Arc<AppState>,
    parent_session_id: &str,
    operation_id: &str,
    req: SendSubagentRequest,
) -> Result<(SubagentView, bool), SubagentError> {
    if req.message.trim().is_empty() || req.message.len() > MAX_SUBAGENT_PROMPT_BYTES {
        return Err(SubagentError::new(
            "invalid_argument",
            "message must be 1..65536 bytes",
        ));
    }
    if req.background && req.wait_seconds.unwrap_or(0) > 0 {
        return Err(SubagentError::new(
            "invalid_argument",
            "background: true cannot be combined with wait_seconds > 0",
        ));
    }
    let parent_info = state
        .hub
        .session_info(parent_session_id)
        .ok_or_else(|| SubagentError::new("session_not_found", "parent session not found"))?;
    refuse_serialized_subagent(state, &parent_info.meta)?;
    let confirmed_mode = confirmed_session_mode(&state.hub, parent_session_id);
    if !is_unrestricted_mode(&parent_info.meta.provider, confirmed_mode.as_deref()) {
        return Err(SubagentError::new(
            "mode_restricted",
            "sending messages to durable subagents requires unrestricted parent mode",
        ));
    }
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SubagentError::new("storage_unavailable", "durable storage unavailable"))?;
    let args_hash = crate::managed_calls::canonical_digest(&json!({
        "subagent_id": req.subagent_id,
        "message": req.message,
        "background": req.background,
    }));
    let existing_child_id = store
        .subagent_session(parent_session_id, &req.subagent_id)
        .await
        .ok()
        .flatten()
        .map(|rec| rec.child_session_id);
    // Its swarm limits how often a worker is prompted.
    if !req.for_swarm
        && existing_child_id
            .as_deref()
            .is_some_and(|child| state.hub.is_swarm_worker(child))
    {
        return Err(SubagentError::new(
            "swarm_worker",
            "this is a swarm worker; post to the swarm board and name it",
        ));
    }
    let turn_lease = existing_child_id
        .as_deref()
        .map(|cid| state.hub.acquire_subagent_start_lease(cid));
    let (session, turn) = match store
        .admit_subagent_turn(AdmitSubagentTurn {
            parent_session_id: parent_session_id.to_owned(),
            subagent_id: req.subagent_id.clone(),
            operation_id: operation_id.to_owned(),
            args_hash,
            prompt_preview: req.message.clone(),
            now_ms: now_ms(),
        })
        .await
        .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
    {
        AdmitSubagentTurnOutcome::Admitted { session, turn } => (*session, turn),
        AdmitSubagentTurnOutcome::Replayed { session, .. } => {
            return Ok((SubagentView::from_record(&session), true));
        }
        AdmitSubagentTurnOutcome::OperationConflict => {
            return Err(SubagentError::new(
                "operation_conflict",
                "operation id used with different arguments",
            ));
        }
        AdmitSubagentTurnOutcome::NotFound => {
            return Err(SubagentError::new(
                "subagent_not_found",
                "durable subagent not found",
            ));
        }
        AdmitSubagentTurnOutcome::Busy => {
            return Err(SubagentError::new(
                "subagent_busy",
                "subagent is currently running a turn",
            ));
        }
        AdmitSubagentTurnOutcome::Killed => {
            return Err(SubagentError::new(
                "subagent_killed",
                "subagent has been killed",
            ));
        }
        AdmitSubagentTurnOutcome::NotReusable => {
            return Err(SubagentError::new(
                "subagent_failed",
                "failed subagent cannot accept follow-up messages",
            ));
        }
        AdmitSubagentTurnOutcome::AccountUnavailable => {
            return Err(SubagentError::new(
                "account_unavailable",
                "provider account unavailable",
            ));
        }
        AdmitSubagentTurnOutcome::ParentActiveLimit => {
            return Err(SubagentError::new(
                "parent_active_limit",
                "maximum 4 active durable subagents per parent reached",
            ));
        }
        AdmitSubagentTurnOutcome::MachineActiveLimit => {
            return Err(SubagentError::new(
                "machine_active_limit",
                "maximum 8 active durable subagents on runtime Machine reached",
            ));
        }
    };

    emit_parent_subagent_update(state, &session, None).await;
    state.hub.submit_automatic(
        &session.child_session_id,
        req.message,
        format!("subagent-turn:{}:{}", session.subagent_id, turn.turn_seq),
        "subagent_turn",
    );
    drop(turn_lease);

    let wait = req.wait_seconds.filter(|_| !req.background);
    Ok((
        view_after_wait(state, session, turn.turn_seq, wait).await?,
        false,
    ))
}

/// The subagent as it is now, or once the turn settles within the wait asked for.
async fn view_after_wait(
    state: &Arc<AppState>,
    session: SubagentSessionRecord,
    turn_seq: i64,
    wait_seconds: Option<u64>,
) -> Result<SubagentView, SubagentError> {
    let Some(wait_secs) = wait_seconds.filter(|secs| *secs > 0) else {
        return Ok(SubagentView::from_record(&session));
    };
    let latest = wait_for_turn_settle(
        state,
        &session.parent_session_id,
        &session.subagent_id,
        turn_seq,
        wait_secs,
    )
    .await?;
    Ok(SubagentView::from_record(&latest))
}

async fn wait_for_turn_settle(
    state: &Arc<AppState>,
    parent_session_id: &str,
    subagent_id: &str,
    expected_turn_seq: i64,
    wait_seconds: u64,
) -> Result<SubagentSessionRecord, SubagentError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SubagentError::new("storage_unavailable", "durable storage unavailable"))?;
    let deadline =
        Instant::now() + Duration::from_secs(wait_seconds.min(MAX_SUBAGENT_READ_WAIT_SECS));
    loop {
        let Some(rec) = store
            .subagent_session(parent_session_id, subagent_id)
            .await
            .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
        else {
            return Err(SubagentError::new(
                "subagent_not_found",
                "durable subagent not found",
            ));
        };
        if !rec.state.is_active() || rec.active_turn_seq > expected_turn_seq {
            withdraw_notices_for_result_read(
                state,
                parent_session_id,
                subagent_id,
                rec.active_turn_seq,
            )
            .await;
            return Ok(rec);
        }
        if Instant::now() >= deadline {
            return Ok(rec);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Long-poll `wait_seconds <= 30` and withdraw pending `subagent-notice:` rows
/// (`turn_seq <= read_turn_seq`) under the settlement fence once settled.
pub async fn read_subagent(
    state: &Arc<AppState>,
    parent_session_id: &str,
    subagent_id: &str,
    wait_seconds: u64,
) -> Result<SubagentView, SubagentError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SubagentError::new("storage_unavailable", "durable storage unavailable"))?;
    let clamped = wait_seconds.min(MAX_SUBAGENT_READ_WAIT_SECS);
    let deadline = Instant::now() + Duration::from_secs(clamped);
    loop {
        let Some(rec) = store
            .subagent_session(parent_session_id, subagent_id)
            .await
            .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
        else {
            return Err(SubagentError::new(
                "subagent_not_found",
                "durable subagent not found",
            ));
        };
        if !rec.state.is_active() {
            withdraw_notices_for_result_read(
                state,
                parent_session_id,
                subagent_id,
                rec.active_turn_seq,
            )
            .await;
            return Ok(SubagentView::from_record(&rec));
        }
        if Instant::now() >= deadline {
            return Ok(SubagentView::from_record(&rec));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Kill one or all durable subagents owned by `parent_session_id`, transitioning
/// them to `stopping` and scheduling confirmed Machine `Close` + child deletion.
pub async fn kill_subagents(
    state: &Arc<AppState>,
    parent_session_id: &str,
    subagent_ids: Option<Vec<String>>,
    all: bool,
) -> Result<Vec<SubagentView>, SubagentError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SubagentError::new("storage_unavailable", "durable storage unavailable"))?;
    let targets = if all {
        store
            .mark_all_subagents_stopping_for_parent(parent_session_id, now_ms())
            .await
            .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
    } else {
        let ids = subagent_ids.unwrap_or_default();
        if ids.is_empty() {
            return Err(SubagentError::new(
                "invalid_argument",
                "provide subagent_ids or all: true",
            ));
        }
        let mut out = Vec::new();
        for sid in ids {
            if let Some(rec) = store
                .mark_subagent_stopping(parent_session_id, &sid, now_ms())
                .await
                .map_err(|e| SubagentError::new("storage_error", e.to_string()))?
            {
                out.push(rec);
            }
        }
        out
    };
    let mut views = Vec::with_capacity(targets.len());
    for rec in targets {
        let _ = state
            .supervisor
            .send(&rec.child_session_id, AgentCommand::Cancel);
        emit_parent_subagent_update(state, &rec, None).await;
        views.push(SubagentView::from_record(&rec));
        let st = Arc::clone(state);
        tokio::spawn(async move {
            reconcile::cleanup_stopping_subagent(&st, &rec).await;
        });
    }
    Ok(views)
}

/// Withdraw all pending `enqueued` notices for `(parent, subagent_id)` with
/// `turn_seq <= max_turn_seq` under the Hub settlement fence (`pending_commit_lock`).
pub async fn withdraw_notices_for_result_read(
    state: &Arc<AppState>,
    parent_session_id: &str,
    subagent_id: &str,
    max_turn_seq: i64,
) {
    let _commit_guard = state.hub.pending_commit_lock(parent_session_id).await;
    if let Some(store) = state.store.as_ref() {
        let _ = store
            .withdraw_subagent_notices_up_to(
                parent_session_id,
                subagent_id,
                max_turn_seq,
                "result_read",
                now_ms(),
            )
            .await;
    }
    for seq in 1..=max_turn_seq.max(0) {
        let cid = completion_id_for_subagent_turn(subagent_id, seq);
        state.hub.clear_all_notice_claims(parent_session_id, &cid);
        let _ = state.hub.withdraw_queued_by_cmid(parent_session_id, &cid);
    }
}

/// Submit `subagent-notice:<subagent_id>:<turn_seq>` to Hub if its durable notice
/// row is still unclaimed `enqueued`.
pub async fn submit_subagent_notice_if_enqueued(
    state: &Arc<AppState>,
    parent_session_id: &str,
    completion_id: &str,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let _commit_guard = state.hub.pending_commit_lock(parent_session_id).await;
    let Ok(Some(notice)) = store
        .subagent_notice(parent_session_id, completion_id)
        .await
    else {
        return;
    };
    if notice.state != NoticeDeliveryState::Enqueued || notice.dispatch_started_at_ms.is_some() {
        return;
    }
    if state
        .hub
        .session_info(parent_session_id)
        .is_none_or(|info| info.meta.closing)
    {
        let _ = store
            .mark_call_notice_unknown(
                parent_session_id,
                completion_id,
                "parent_unavailable",
                None,
                now_ms(),
            )
            .await;
        return;
    }
    state.hub.submit_automatic(
        parent_session_id,
        notice.notice_text,
        completion_id.to_owned(),
        "subagent",
    );
}

#[must_use]
pub fn is_durable_subagent_id(subagent_id: &str) -> bool {
    cowboy::model::short_id::is_prefixed_crockford(
        subagent_id,
        "sub",
        cowboy::model::short_id::TIER_M,
    ) || subagent_id
        .strip_prefix("sub-")
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Legacy clients must echo the exact Controller task target before Stop.
pub async fn try_handle_ui_cancel(
    state: &Arc<AppState>,
    parent_session_id: &str,
    subagent_id: &str,
    target: Option<&SubagentStopTarget>,
    operation: Option<&str>,
) -> Result<(), String> {
    let (Some(target), Some(operation)) = (target, operation) else {
        return Err("stale: reload the task and supply its observed turn target".into());
    };
    stop_subagent_turn(state, parent_session_id, subagent_id, target, operation)
        .await
        .map(|_| ())
        .map_err(|error| format!("{}: {}", error.code, error.message))
}

/// Mark all non-killed durable subagents of a deleted parent `stopping` and
/// schedule confirmed child cleanup.
pub async fn mark_stopping_for_parent_delete(state: &Arc<AppState>, parent_session_id: &str) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(rows) = store
        .mark_all_subagents_stopping_for_parent(parent_session_id, now_ms())
        .await
    else {
        return;
    };
    for rec in rows {
        let _ = state
            .supervisor
            .send(&rec.child_session_id, AgentCommand::Cancel);
        let st = Arc::clone(state);
        tokio::spawn(async move {
            reconcile::cleanup_stopping_subagent(&st, &rec).await;
        });
    }
}

/// Format the concise `[Matrix]` completion notice injected into the parent session.
#[must_use]
pub fn format_subagent_notice(
    rec: &SubagentSessionRecord,
    turn_seq: i64,
    turn_state: SubagentTurnState,
    report: Option<&str>,
    error: Option<&str>,
) -> String {
    let status = match turn_state {
        SubagentTurnState::Completed => "completed",
        SubagentTurnState::Stopped => "stopped",
        SubagentTurnState::Failed => "failed",
        SubagentTurnState::Starting | SubagentTurnState::Running => "finished",
    };
    let mut text = format!(
        "[Matrix] Durable subagent {} ({}, turn {}, workspace {} at {}) {}.",
        rec.subagent_id,
        rec.role,
        turn_seq,
        rec.workspace_mode.as_str(),
        rec.workspace_path,
        status,
    );
    if let Some(err) = error.filter(|s| !s.trim().is_empty()) {
        text.push_str("\nError: ");
        text.push_str(&err.chars().take(500).collect::<String>());
    }
    if let Some(body) = report.filter(|s| !s.trim().is_empty()) {
        text.push_str("\nResult:\n");
        text.push_str(&body.chars().take(4000).collect::<String>());
    }
    text.push_str(&format!(
        "\nInspect with ManageSubagents(action=\"status\", subagent_id=\"{}\"), continue with SendSubagentMessage, or clean up with ManageSubagents(action=\"kill\", subagent_ids=[\"{}\"]).",
        rec.subagent_id, rec.subagent_id
    ));
    text
}

/// Tier B inherits the parent's credential scope and requires another
/// worker. A serialized parent cannot wait for that second account owner.
fn refuse_serialized_subagent(state: &AppState, parent: &SessionMeta) -> Result<(), SubagentError> {
    state
        .machine_control
        .check_account_admission(
            &parent.machine_id,
            &parent.provider,
            &parent.provider_account_id,
        )
        .map_err(|code| SubagentError::new(code, code))?;
    if state.machine_control.account_is_serialized(
        &parent.machine_id,
        &parent.provider,
        &parent.provider_account_id,
    ) {
        return Err(SubagentError::new(
            "account_busy",
            "The serialized account belongs to the parent worker; stop it before starting another account operation.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn durable_subagent_id_accepts_legacy_hex_and_short_crockford() {
        for id in [
            "sub-0123456789abcdef0123456789abcdef",
            "sub-0123456789ABCDEF0123456789ABCDEF",
            "sub-zzzzzzzz",
            "sub-12345678",
        ] {
            assert!(super::is_durable_subagent_id(id), "{id}");
        }
        for id in [
            "sub-abcdefg",
            "sub-abcdefghj",
            "sub-ii234567",
            "sub-ABCDEFGH",
            "x-abcdefgh",
        ] {
            assert!(!super::is_durable_subagent_id(id), "{id}");
        }
    }

    use super::*;

    fn register_test_session(hub: &Hub, id: &str) {
        hub.create_session(crate::core::SessionRegistration {
            id: id.to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "ovh".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp/work".to_owned(),
            title: id.to_owned(),
            origin: SessionOrigin::Api,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
    }

    #[test]
    fn validate_requested_model_checks_advertised_flat_and_grouped_options() {
        let hub = Hub::new();
        register_test_session(&hub, "parent-1");
        hub.set_config_options(
            "parent-1",
            json!([{
                "id": "model",
                "category": "model",
                "currentValue": "gemini-4-neon",
                "options": [
                    { "value": "gemini-4-neon", "name": "Gemini 4 Neon" },
                    {
                        "group": "claude",
                        "options": [
                            { "value": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5" }
                        ]
                    }
                ]
            }]),
        );

        assert_eq!(
            validate_requested_model(&hub, "parent-1", Some("  claude-sonnet-5-5  ")).unwrap(),
            Some("claude-sonnet-5-5".to_owned())
        );
        assert_eq!(
            validate_requested_model(&hub, "parent-1", Some("gemini-4-neon")).unwrap(),
            Some("gemini-4-neon".to_owned())
        );
        assert_eq!(
            validate_requested_model(&hub, "parent-1", None).unwrap(),
            None
        );

        let err = validate_requested_model(&hub, "parent-1", Some("unknown-model")).unwrap_err();
        assert_eq!(err.code, "invalid_model");

        let empty_err = validate_requested_model(&hub, "parent-1", Some("   ")).unwrap_err();
        assert_eq!(empty_err.code, "invalid_model");

        // Fail closed when parent has no advertised model options yet.
        register_test_session(&hub, "parent-unloaded");
        let unloaded_err =
            validate_requested_model(&hub, "parent-unloaded", Some("gemini-4-neon")).unwrap_err();
        assert_eq!(unloaded_err.code, "model_options_unavailable");
        assert_eq!(
            validate_requested_model(&hub, "parent-unloaded", None).unwrap(),
            None
        );
    }

    #[test]
    fn child_model_preference_persists_on_hub_for_worker_launch() {
        let hub = Hub::new();
        register_test_session(&hub, "child-1");
        hub.set_config_preference(
            "child-1",
            "model".to_owned(),
            serde_json::Value::String("claude-sonnet-5-5".to_owned()),
        )
        .expect("set model preference");
        let prefs = hub.config_preferences("child-1").expect("prefs");
        assert_eq!(prefs["model"], "claude-sonnet-5-5");
    }
}

#[cfg(test)]
mod owner_policy_tests {
    use super::*;
    use crate::server::agents::tests_support::deny_parent;

    #[tokio::test]
    async fn retrying_an_accepted_subagent_replays_after_the_account_turns_owner_only() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (owner, parent) = deny_parent(state, "sub-parent").await;
        let store = state.store.as_ref().unwrap();
        store
            .insert_session(&state.hub.session_info(&parent).unwrap().meta)
            .await
            .unwrap();
        // A new operation on the denied Account is refused.
        let refused = refuse_new_child(state, &parent, "op-new")
            .await
            .unwrap_err();
        assert_eq!(refused.code, "agent_initiated_use_denied");
        // An operation accepted before the switch still replays its receipt.
        store
            .admit_subagent_start(AdmitSubagentStart {
                subagent_id: "sub-aaaaaaaa".into(),
                parent_session_id: parent.clone(),
                child_session_id: "child-1".into(),
                operation_id: "op-old".into(),
                args_hash: "hash".into(),
                owner_user_id: owner,
                provider_account_id: String::new(),
                runtime_machine_id: "hawk".into(),
                target_machine_id: "hawk".into(),
                type_name: "research".into(),
                role: "Inspector".into(),
                workspace_mode: SubagentWorkspaceMode::Share,
                model: None,
                enable_write_tools: false,
                enable_mcp_tools: false,
                prompt_preview: "work".into(),
                clear_generation: 0,
                now_ms: 1,
            })
            .await
            .unwrap();
        assert!(refuse_new_child(state, &parent, "op-old").await.is_ok());
    }
}
