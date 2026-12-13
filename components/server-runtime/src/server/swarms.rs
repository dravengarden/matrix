//! Controller-owned Stage 3 Cowboy-Hosted Swarm coordinator
//! (`docs/antigravity-stage3-swarm-design.md` Revision 5).
//!
//! Swarm workers are first-class Cowboy sessions (`system: false`, carrying
//! worker-only `SessionMeta.{swarm_id, swarm_coordinator_id, swarm_member_id,
//! swarm_member_name, swarm_policy}`) prepared via `execution::sessions`.
//! Coordinators NEVER carry `SessionMeta.swarm_*` fields and are identified
//! strictly via `swarms.coordinator_session_id`.

pub mod board;
pub mod http;
pub mod reconcile;
pub mod spawn;

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::acp::AgentCommand;
use crate::core::SessionMeta;
use crate::machine_protocol::{
    FORK_WORKSPACE_MODE_PROTOCOL_VERSION, SWARM_LAUNCH_POLICY_PROTOCOL_VERSION,
};
use crate::store::NoticeDeliveryState;
use crate::store::swarms::{
    AdmitCoordinatorWakeOutcome, AdmitSwarmWakeOutcome, COORDINATOR_PARTICIPANT_ID,
    SwarmMemberRecord, SwarmMemberState, SwarmMessageRecord, SwarmReadCursorRecord, SwarmRecord,
    SwarmState, SwarmTaskRecord,
};

use super::AppState;
use super::capability_exposure::{self, Capability};
use super::subagents::confirmed_session_mode;

pub use board::{
    PostMessageRequest, ReadBoardRequest, owner_post_message, owner_read_messages_tail,
    swarm_claim, swarm_complete_task, swarm_post, swarm_read,
};
pub use spawn::{AddWorkerRequest, kill_swarm_member_by_id, swarm_add, swarm_kill, swarm_model};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmError {
    pub code: &'static str,
    pub message: String,
}

impl SwarmError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Workers run on the caller's Account: owner-started only unless allowed.
    async fn check_account(state: &AppState, meta: &SessionMeta) -> Result<(), Self> {
        let denied = crate::server::agents::initiated::child_allowed(state, meta).await;
        denied.map_err(|refusal| Self::new(refusal.code, refusal.message()))
    }

    fn check_creation(state: &AppState, meta: &SessionMeta) -> Result<(), Self> {
        if !capability_exposure::policy(state, meta).swarm {
            let (code, message) = capability_exposure::refusal(Capability::Swarm, meta);
            return Err(Self::new(code, message));
        }
        Ok(())
    }
}

pub(crate) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub(crate) fn is_unrestricted_mode(provider: &str, mode: Option<&str>) -> bool {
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

/// Returns `true` iff `session_id` is a root session eligible to host a Stage 3
/// Cowboy-hosted Swarm (`capabilities.experimental.cowboySwarm.enabled`).
#[must_use]
pub fn session_supports_swarm(state: &AppState, session_id: &str) -> bool {
    let Some(info) = state.hub.session_info(session_id) else {
        return false;
    };
    if info.meta.system
        || info.meta.closing
        || info.meta.trashed_at_ms.is_some()
        || info.meta.is_orchestrated_child()
        || state.hub.is_managed_child(session_id)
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
    if binding.managed.is_some() {
        return false;
    }
    state.machine_control.machine_supports(
        &binding.environment.machine_id,
        FORK_WORKSPACE_MODE_PROTOCOL_VERSION,
    ) && state
        .machine_control
        .machine_supports(&info.meta.machine_id, SWARM_LAUNCH_POLICY_PROTOCOL_VERSION)
}

#[derive(Debug, Clone)]
pub(crate) enum SwarmActor {
    Coordinator {
        session_id: String,
        meta: Box<SessionMeta>,
    },
    Worker {
        member: Box<SwarmMemberRecord>,
        swarm: Box<SwarmRecord>,
    },
}

pub(crate) async fn resolve_actor(
    state: &AppState,
    caller_session_id: &str,
) -> Result<SwarmActor, SwarmError> {
    let meta = state
        .hub
        .session_info(caller_session_id)
        .ok_or_else(|| SwarmError::new("session_not_found", "caller session not found"))?
        .meta;
    if let Some(member_id) = meta.swarm_member_id.as_deref() {
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
        let member = store
            .swarm_member_by_id(member_id)
            .await
            .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
            .ok_or_else(|| SwarmError::new("member_not_found", "swarm member not found"))?;
        if member.session_id != caller_session_id {
            return Err(SwarmError::new(
                "permission_denied",
                "swarm member session mismatch",
            ));
        }
        let swarm = store
            .swarm_by_id(&member.swarm_id)
            .await
            .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
            .ok_or_else(|| SwarmError::new("swarm_not_found", "swarm not found"))?;
        Ok(SwarmActor::Worker {
            member: Box::new(member),
            swarm: Box::new(swarm),
        })
    } else {
        if meta.system
            || meta.closing
            || meta.is_orchestrated_child()
            || state.hub.is_managed_child(caller_session_id)
        {
            return Err(SwarmError::new(
                "permission_denied",
                "this session cannot coordinate a swarm",
            ));
        }
        Ok(SwarmActor::Coordinator {
            session_id: caller_session_id.to_owned(),
            meta: Box::new(meta),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SwarmStatusView {
    pub swarm: Option<SwarmRecord>,
    pub members: Vec<SwarmMemberRecord>,
    pub tasks: Vec<SwarmTaskRecord>,
    pub cursors: Vec<SwarmReadCursorRecord>,
    pub role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_member_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_member_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_depth: Option<i16>,
    pub visible_channels: Vec<String>,
}

/// Read current Swarm overview (Coordinator sees latest active/closing/closed
/// Swarm; Worker sees strictly its own Swarm filtered to its visible channels).
pub async fn swarm_status(
    state: &AppState,
    caller_session_id: &str,
) -> Result<SwarmStatusView, SwarmError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
    match resolve_actor(state, caller_session_id).await? {
        SwarmActor::Coordinator { session_id, .. } => {
            let swarm = store
                .latest_swarm_for_coordinator(&session_id)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
            let Some(swarm) = swarm else {
                return Ok(SwarmStatusView {
                    swarm: None,
                    members: Vec::new(),
                    tasks: Vec::new(),
                    cursors: Vec::new(),
                    role: "coordinator",
                    self_member_id: None,
                    self_member_name: None,
                    self_depth: None,
                    visible_channels: vec!["main".to_owned()],
                });
            };
            let members = store
                .list_swarm_members(&swarm.swarm_id)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
            let tasks = store
                .list_swarm_tasks(&swarm.swarm_id)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
            let cursors = store
                .list_swarm_cursors(&swarm.swarm_id, None)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
            let visible_channels = store
                .list_swarm_channels(&swarm.swarm_id)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
            Ok(SwarmStatusView {
                swarm: Some(swarm),
                members,
                tasks,
                cursors,
                role: "coordinator",
                self_member_id: None,
                self_member_name: None,
                self_depth: None,
                visible_channels,
            })
        }
        SwarmActor::Worker { member, swarm, .. } => {
            let visible: BTreeSet<&str> = member.channels.iter().map(String::as_str).collect();
            let swarm_id = swarm.swarm_id.clone();
            let redacted_swarm = redact_swarm_for_worker(*swarm, &visible);
            let members = store
                .list_swarm_members(&swarm_id)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
                .into_iter()
                .map(|m| redact_member_for_worker(&member, &visible, m))
                .collect();
            let tasks = store
                .list_swarm_tasks(&swarm_id)
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
                .into_iter()
                .filter(|t| visible.contains(t.channel.as_str()))
                .collect();
            let cursors = store
                .list_swarm_cursors(&swarm_id, Some(&member.member_id))
                .await
                .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
            Ok(SwarmStatusView {
                swarm: Some(redacted_swarm),
                members,
                tasks,
                cursors,
                role: "worker",
                self_member_id: Some(member.member_id),
                self_member_name: Some(member.name),
                self_depth: Some(member.depth),
                visible_channels: member.channels,
            })
        }
    }
}

/// Redact coordinator/account/machine private identifiers and unsubscribed plan
/// sections from `SwarmRecord` before returning `swarm.status` to a worker.
pub(crate) fn redact_swarm_for_worker(
    mut swarm: SwarmRecord,
    visible_channels: &BTreeSet<&str>,
) -> SwarmRecord {
    swarm.plan_json = redact_plan_json_for_channels(&swarm.plan_json, visible_channels);
    swarm.coordinator_session_id.clear();
    swarm.owner_user_id.clear();
    swarm.provider_account_id.clear();
    swarm.runtime_machine_id.clear();
    swarm.target_machine_id.clear();
    swarm
}

/// Redact peer member records before returning `swarm.status` to a worker so
/// private briefs (`initial_prompt`), coordinator fork snapshots, peer session/
/// account/workspace paths, error strings, and unsubscribed channels never leak.
pub(crate) fn redact_member_for_worker(
    caller: &SwarmMemberRecord,
    visible_channels: &BTreeSet<&str>,
    mut m: SwarmMemberRecord,
) -> SwarmMemberRecord {
    // Internal Turn-1 prompt/fork snapshot is NEVER exposed in worker status views.
    m.initial_prompt = None;
    let is_self_or_own_helper =
        m.member_id == caller.member_id || m.spawned_by_id == caller.member_id;
    if !is_self_or_own_helper {
        m.session_id.clear();
        m.owner_user_id.clear();
        m.provider_account_id.clear();
        m.workspace_path.clear();
        m.branch_name = None;
        m.forked_from_session_id = None;
        m.last_error = None;
        m.channels
            .retain(|ch| visible_channels.contains(ch.as_str()));
        if !visible_channels.contains(m.assignment_channel.as_str()) {
            m.assignment_channel.clear();
        }
    }
    m
}

fn redact_plan_json_for_channels(plan_json: &str, visible: &BTreeSet<&str>) -> String {
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(plan_json) else {
        return "{}".to_owned();
    };
    for key in ["tasks", "groups"] {
        if let Some(items) = val.get_mut(key).and_then(|t| t.as_array_mut()) {
            items.retain(|item| {
                let ch = item
                    .get("channel")
                    .and_then(|c| c.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("main");
                visible.contains(ch)
            });
        }
    }
    serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_owned())
}

/// Return valid model IDs for the Swarm's coordinator session.
pub async fn swarm_models(
    state: &AppState,
    caller_session_id: &str,
) -> Result<serde_json::Value, SwarmError> {
    let coord_id = match resolve_actor(state, caller_session_id).await? {
        SwarmActor::Coordinator { session_id, .. } => session_id,
        SwarmActor::Worker { swarm, .. } => swarm.coordinator_session_id,
    };
    let options = state.hub.persisted_config_options(&coord_id);
    let mut models = Vec::new();
    let mut current_model = None;
    if let Some(arr) = options.as_ref().and_then(|v| v.as_array()) {
        for opt in arr {
            if opt.get("id").and_then(|v| v.as_str()) == Some("model") {
                current_model = opt
                    .get("currentValue")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                if let Some(items) = opt.get("options").and_then(|v| v.as_array()) {
                    collect_model_entries(items, &mut models);
                }
            }
        }
    }
    Ok(serde_json::json!({
        "current_model": current_model,
        "models": models,
    }))
}

fn collect_model_entries(items: &[serde_json::Value], out: &mut Vec<serde_json::Value>) {
    for item in items {
        if let Some(value) = item.get("value").and_then(|v| v.as_str()) {
            out.push(serde_json::json!({
                "id": value,
                "name": item.get("name").and_then(|v| v.as_str()).unwrap_or(value),
            }));
        }
        if let Some(nested) = item.get("options").and_then(|v| v.as_array()) {
            collect_model_entries(nested, out);
        }
    }
}

async fn ensure_or_load_coordinator_swarm(
    state: &AppState,
    store: &crate::store::Store,
    session_id: &str,
    meta: &SessionMeta,
    initial_title: Option<&str>,
) -> Result<SwarmRecord, SwarmError> {
    if let Some(sw) = store
        .active_swarm_for_coordinator(session_id)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
    {
        return Ok(sw);
    }
    SwarmError::check_creation(state, meta)?;
    if !session_supports_swarm(state, session_id) {
        return Err(SwarmError::new(
            "swarm_unavailable",
            "Swarm requires target Machine >= 54 and runtime Machine >= 59",
        ));
    }
    let binding = meta
        .execution_binding
        .as_ref()
        .and_then(|b| b.decode().ok())
        .ok_or_else(|| SwarmError::new("swarm_unavailable", "missing execution binding"))?;
    let clear_gen = store
        .session_widget_generation(session_id)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
    let default_title = initial_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let t = meta.title.trim();
            (!t.is_empty()).then_some(t)
        })
        .unwrap_or("Swarm");
    store
        .ensure_active_swarm(crate::store::swarms::EnsureSwarmRequest {
            swarm_id: cowboy::model::short_id::mint_s("swm"),
            coordinator_session_id: session_id.to_owned(),
            owner_user_id: meta
                .owner_user_id
                .clone()
                .unwrap_or_else(|| "system".to_owned()),
            provider_account_id: meta.provider_account_id.as_str().to_owned(),
            runtime_machine_id: meta.machine_id.clone(),
            target_machine_id: binding.environment.machine_id,
            title: default_title.to_owned(),
            clear_generation: clear_gen,
            now_ms: now_ms(),
        })
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))
}

/// Update Swarm title (Coordinator only; may create the active Swarm if called first).
pub async fn swarm_title(
    state: &Arc<AppState>,
    caller_session_id: &str,
    title: &str,
) -> Result<SwarmRecord, SwarmError> {
    let SwarmActor::Coordinator { session_id, meta } =
        resolve_actor(state, caller_session_id).await?
    else {
        return Err(SwarmError::new(
            "permission_denied",
            "only the swarm coordinator can set the swarm title",
        ));
    };
    let trimmed = title.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err(SwarmError::new(
            "invalid_argument",
            "title must be 1..256 bytes",
        ));
    }
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
    let swarm =
        ensure_or_load_coordinator_swarm(state, store, &session_id, &meta, Some(trimmed)).await?;
    let updated = store
        .set_swarm_title(&swarm.swarm_id, trimmed, now_ms())
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .ok_or_else(|| SwarmError::new("swarm_not_active", "swarm is not active"))?;
    state
        .hub
        .broadcast_swarm_updated(&session_id, &updated.swarm_id);
    Ok(updated)
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanTaskInput {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    pub title: String,
    #[serde(default)]
    pub body: String,
}

/// Update Swarm plan JSON & optional pending task queue (Coordinator only; may
/// create the active Swarm if called first).
pub async fn swarm_plan(
    state: &Arc<AppState>,
    caller_session_id: &str,
    plan: serde_json::Value,
    tasks: Vec<PlanTaskInput>,
) -> Result<SwarmRecord, SwarmError> {
    let SwarmActor::Coordinator { session_id, meta } =
        resolve_actor(state, caller_session_id).await?
    else {
        return Err(SwarmError::new(
            "permission_denied",
            "only the swarm coordinator can update the swarm plan",
        ));
    };
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
    let swarm = ensure_or_load_coordinator_swarm(state, store, &session_id, &meta, None).await?;
    let plan_json = serde_json::to_string(&plan)
        .map_err(|e| SwarmError::new("invalid_argument", e.to_string()))?;
    let mut rows = Vec::with_capacity(tasks.len());
    for t in tasks {
        let title = t.title.trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let task_id = t
            .task_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| cowboy::model::short_id::mint_m("task"));
        let ch = t
            .channel
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "main".to_owned());
        rows.push((task_id, ch, title, t.body));
    }
    let updated = store
        .set_swarm_plan(&swarm.swarm_id, &plan_json, &rows, now_ms())
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .ok_or_else(|| SwarmError::new("swarm_not_active", "swarm is not active"))?;
    state
        .hub
        .broadcast_swarm_updated(&session_id, &updated.swarm_id);
    Ok(updated)
}

/// Stop/hold one Swarm member by immutable `member_id` (Owner or Coordinator).
pub async fn stop_swarm_member(
    state: &Arc<AppState>,
    coordinator_session_id: &str,
    member_id: &str,
) -> Result<SwarmMemberRecord, SwarmError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
    let swarm = store
        .latest_swarm_for_coordinator(coordinator_session_id)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .ok_or_else(|| SwarmError::new("swarm_not_found", "no swarm for session"))?;
    let updated = store
        .set_swarm_member_held(&swarm.swarm_id, member_id, true, now_ms())
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .ok_or_else(|| SwarmError::new("member_not_found", "swarm member not found"))?;
    withdraw_unstamped_notices_for_member(state, &updated, "member_held").await;
    if updated.state.is_active() {
        let _ = state
            .supervisor
            .send(&updated.session_id, AgentCommand::Cancel);
    }
    state
        .hub
        .broadcast_swarm_updated(coordinator_session_id, &swarm.swarm_id);
    Ok(updated)
}

/// Clear `held` on one Swarm member by immutable `member_id` and immediately
/// attempt to wake it if undelivered board messages exist.
pub async fn resume_swarm_member(
    state: &Arc<AppState>,
    coordinator_session_id: &str,
    member_id: &str,
) -> Result<SwarmMemberRecord, SwarmError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
    let swarm = store
        .active_swarm_for_coordinator(coordinator_session_id)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .ok_or_else(|| SwarmError::new("swarm_not_found", "no active swarm for session"))?;
    let updated = store
        .set_swarm_member_held(&swarm.swarm_id, member_id, false, now_ms())
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .ok_or_else(|| SwarmError::new("member_not_found", "swarm member not found"))?;
    state
        .hub
        .broadcast_swarm_updated(coordinator_session_id, &swarm.swarm_id);
    if updated.state == SwarmMemberState::Waiting {
        try_wake_member(state, &swarm.swarm_id, member_id).await;
    }
    Ok(updated)
}

/// Close an active Swarm: marks `closing`, stops and confirms cleanup of all
/// live members, and closes the Swarm once all members are confirmed terminal.
pub async fn close_swarm(
    state: &Arc<AppState>,
    coordinator_session_id: &str,
) -> Result<SwarmRecord, SwarmError> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| SwarmError::new("storage_unavailable", "durable storage unavailable"))?;
    let now = now_ms();
    let Some(swarm) = store
        .mark_swarm_closing_for_coordinator(coordinator_session_id, now)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
    else {
        return Err(SwarmError::new(
            "swarm_not_found",
            "no active or closing swarm for session",
        ));
    };
    let members = store
        .list_swarm_members(&swarm.swarm_id)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?;
    for member in members {
        if !member.state.is_terminal()
            || member.cleanup_state != crate::store::swarms::SwarmCleanupState::Confirmed
        {
            let _ = store
                .mark_swarm_member_stopping(&swarm.swarm_id, &member.member_id, None, now)
                .await;
            let _ = state
                .supervisor
                .send(&member.session_id, AgentCommand::Cancel);
            let st = Arc::clone(state);
            let m = member.clone();
            tokio::spawn(async move {
                reconcile::cleanup_stopping_member(&st, &m).await;
            });
        }
    }
    let _ = store.try_mark_swarm_closed(&swarm.swarm_id, now_ms()).await;
    let latest = store
        .swarm_by_id(&swarm.swarm_id)
        .await
        .map_err(|e| SwarmError::new("storage_error", e.to_string()))?
        .unwrap_or(swarm);
    state
        .hub
        .broadcast_swarm_updated(coordinator_session_id, &latest.swarm_id);
    Ok(latest)
}

/// Called when a Coordinator session is trashed or deleted.
pub async fn mark_closing_for_coordinator_delete(
    state: &Arc<AppState>,
    coordinator_session_id: &str,
) {
    let _ = close_swarm(state, coordinator_session_id).await;
}

/// Sync `swarms.write_fence` when Coordinator's confirmed mode changes.
/// - Entering plan/restricted mode (`fenced = true`): cancels every currently
///   `working` write-enabled worker and withdraws unstamped notices for them.
/// - Returning to unrestricted mode (`fenced = false`): drains deferred wakes
///   for any `waiting` write-enabled workers with undelivered messages.
pub async fn on_coordinator_config_updated(state: &Arc<AppState>, coordinator_session_id: &str) {
    let Some(info) = state.hub.session_info(coordinator_session_id) else {
        return;
    };
    if info.meta.is_orchestrated_child() {
        return;
    }
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(Some(existing)) = store
        .active_swarm_for_coordinator(coordinator_session_id)
        .await
    else {
        return;
    };
    let mode = confirmed_session_mode(&state.hub, coordinator_session_id);
    let fenced = !is_unrestricted_mode(&info.meta.provider, mode.as_deref());
    if existing.write_fence == fenced {
        return;
    }
    let Ok(Some(updated)) = store
        .set_swarm_write_fence(coordinator_session_id, fenced, now_ms())
        .await
    else {
        return;
    };
    state
        .hub
        .broadcast_swarm_updated(coordinator_session_id, &updated.swarm_id);
    if fenced {
        if let Ok(members) = store.list_swarm_members(&updated.swarm_id).await {
            for m in members {
                if m.enable_write_tools && m.state.is_active() {
                    withdraw_unstamped_notices_for_member(state, &m, "write_fenced").await;
                    let _ = state.supervisor.send(&m.session_id, AgentCommand::Cancel);
                }
            }
        }
    } else {
        drain_deferred_swarm_wakes(state, &updated.runtime_machine_id).await;
    }
}

pub(crate) async fn withdraw_unstamped_notices_for_member(
    state: &Arc<AppState>,
    member: &SwarmMemberRecord,
    reason: &str,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(Some(n)) = store
        .active_swarm_notice_for_participant(&member.swarm_id, &member.member_id)
        .await
    else {
        return;
    };
    if n.state == NoticeDeliveryState::Enqueued && n.dispatch_started_at_ms.is_none() {
        let _commit_guard = state.hub.pending_commit_lock(&member.session_id).await;
        if store
            .withdraw_unstamped_swarm_notice(
                &member.session_id,
                &n.completion_id,
                reason,
                true,
                now_ms(),
            )
            .await
            .unwrap_or(false)
        {
            let _ = state
                .hub
                .withdraw_queued_by_cmid(&member.session_id, &n.completion_id);
        }
    }
}

/// Submit a durable `swarm-notice:` prompt to Hub if still unclaimed `enqueued`.
pub async fn submit_swarm_notice_if_enqueued(
    state: &Arc<AppState>,
    target_session_id: &str,
    completion_id: &str,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let _commit_guard = state.hub.pending_commit_lock(target_session_id).await;
    let Ok(Some(notice)) = store.swarm_notice(target_session_id, completion_id).await else {
        return;
    };
    if notice.state != NoticeDeliveryState::Enqueued || notice.dispatch_started_at_ms.is_some() {
        return;
    }
    if state
        .hub
        .session_info(target_session_id)
        .is_none_or(|info| info.meta.closing)
    {
        let _ = store
            .mark_call_notice_unknown(
                target_session_id,
                completion_id,
                "target_unavailable",
                None,
                now_ms(),
            )
            .await;
        return;
    }
    state.hub.submit_automatic(
        target_session_id,
        notice.notice_text,
        completion_id.to_owned(),
        "swarm",
    );
}

/// Attempt to admit and dispatch a wakeup digest for one Swarm worker.
pub async fn try_wake_member(state: &Arc<AppState>, swarm_id: &str, member_id: &str) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    match store.admit_swarm_wake(swarm_id, member_id, now_ms()).await {
        Ok(AdmitSwarmWakeOutcome::Admitted { member, notice }) => {
            submit_swarm_notice_if_enqueued(state, &member.session_id, &notice.completion_id).await;
            if let Ok(Some(sw)) = store.swarm_by_id(swarm_id).await {
                state
                    .hub
                    .broadcast_swarm_updated(&sw.coordinator_session_id, swarm_id);
            }
        }
        Ok(
            AdmitSwarmWakeOutcome::MemberBudgetExhausted { alert_posted: true }
            | AdmitSwarmWakeOutcome::SwarmBudgetExhausted { alert_posted: true },
        ) => {
            try_wake_coordinator(state, swarm_id).await;
        }
        _ => {}
    }
}

/// Attempt to admit and dispatch a wakeup digest for the Swarm Coordinator.
pub async fn try_wake_coordinator(state: &Arc<AppState>, swarm_id: &str) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    if let Ok(AdmitCoordinatorWakeOutcome::Admitted { notice }) =
        store.admit_coordinator_wake(swarm_id, now_ms()).await
    {
        submit_swarm_notice_if_enqueued(state, &notice.parent_session_id, &notice.completion_id)
            .await;
    }
}

/// Wake a set of immutable participant IDs (`"coordinator"` or `member_id`).
pub async fn try_wake_targets(state: &Arc<AppState>, swarm_id: &str, target_ids: &[String]) {
    let mut seen = BTreeSet::new();
    for id in target_ids {
        if !seen.insert(id.as_str()) {
            continue;
        }
        if id == COORDINATOR_PARTICIPANT_ID {
            try_wake_coordinator(state, swarm_id).await;
        } else {
            try_wake_member(state, swarm_id, id).await;
        }
    }
}

/// Drain deferred wakes in FIFO order (`earliest_pending_seq ASC`) on
/// `runtime_machine_id` whenever an active worker slot opens or `write_fence`
/// clears.
pub async fn drain_deferred_swarm_wakes(state: &Arc<AppState>, runtime_machine_id: &str) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(candidates) = store
        .list_deferred_wake_candidates(runtime_machine_id)
        .await
    else {
        return;
    };
    for cand in candidates {
        match store
            .admit_swarm_wake(&cand.swarm_id, &cand.member_id, now_ms())
            .await
        {
            Ok(AdmitSwarmWakeOutcome::Admitted { member, notice }) => {
                submit_swarm_notice_if_enqueued(state, &member.session_id, &notice.completion_id)
                    .await;
            }
            Ok(AdmitSwarmWakeOutcome::MachineActiveLimit) => break,
            Ok(
                AdmitSwarmWakeOutcome::MemberBudgetExhausted { alert_posted: true }
                | AdmitSwarmWakeOutcome::SwarmBudgetExhausted { alert_posted: true },
            ) => {
                try_wake_coordinator(state, &cand.swarm_id).await;
            }
            _ => {}
        }
    }
}

/// Helper to summarize a Swarm message for UI/API responses.
pub fn format_board_message_summary(msg: &SwarmMessageRecord) -> String {
    format!(
        "#{} [{}] {}: {}",
        msg.seq, msg.channel, msg.sender_name, msg.body
    )
}

/// Commands that are rejected at the client-command gateway when targeting an
/// orchestrated child session (Stage 2 Tier B subagent or Stage 3 Swarm worker).
#[must_use]
pub fn is_external_child_command_blocked(cmd: &crate::core::Inbound) -> bool {
    use crate::core::Inbound;
    matches!(
        cmd,
        Inbound::Prompt { .. }
            | Inbound::Submit { .. }
            | Inbound::RetryTurn { .. }
            | Inbound::ResumeTurn { .. }
            | Inbound::SetConfigOption { .. }
            | Inbound::ResetSession { .. }
            | Inbound::ActivateDraft { .. }
            | Inbound::ActivateAllDrafts { .. }
            | Inbound::RequestSendQueued { .. }
            | Inbound::ForcePushQueued { .. }
            | Inbound::AddDraft { .. }
            | Inbound::EditDraft { .. }
            | Inbound::RemoveDraft { .. }
            | Inbound::ScheduleDraft { .. }
            | Inbound::UnscheduleDraft { .. }
            | Inbound::ClearQueue { .. }
            | Inbound::ClearDrafts { .. }
            | Inbound::SetPaused { .. }
    )
}

#[allow(dead_code)]
fn _swarm_state_is_active(state: SwarmState) -> bool {
    state == SwarmState::Active
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::swarms::{SwarmCleanupState, SwarmWorkspaceMode};

    fn sample_member(id: &str, name: &str, spawned_by: &str, ch: &str) -> SwarmMemberRecord {
        SwarmMemberRecord {
            member_id: id.to_owned(),
            swarm_id: "swm-1".to_owned(),
            name: name.to_owned(),
            session_id: format!("sess-{id}"),
            owner_user_id: "owner-secret".to_owned(),
            provider_account_id: "acct-secret".to_owned(),
            runtime_machine_id: "hawk".to_owned(),
            target_machine_id: "hawk".to_owned(),
            operation_id: "op-1".to_owned(),
            shard_index: 0,
            args_hash: "h".to_owned(),
            spawned_by_id: spawned_by.to_owned(),
            spawned_by_name: spawned_by.to_owned(),
            depth: 1,
            workspace_mode: SwarmWorkspaceMode::Share,
            workspace_path: format!("/private/wt/{id}"),
            branch_name: Some(format!("branch-{id}")),
            model: None,
            enable_write_tools: true,
            enable_mcp_tools: false,
            forked_from_participant_id: Some("coordinator".to_owned()),
            forked_from_session_id: Some("coord-sess".to_owned()),
            forked_before_seq: Some(42),
            fork_mode: Some("transcript_snapshot".to_owned()),
            channels: vec!["main".to_owned(), ch.to_owned()],
            assignment_channel: ch.to_owned(),
            initial_prompt: Some("SECRET COORDINATOR FORK SNAPSHOT".to_owned()),
            state: SwarmMemberState::Working,
            cleanup_state: SwarmCleanupState::Unconfirmed,
            held: false,
            turn_count: 1,
            active_turn_seq: 1,
            turn_start_post_seq: 0,
            wake_generation: 0,
            last_post_seq: 0,
            last_post_at_ms: None,
            last_wake_dispatched_at_ms: None,
            budget_notified_at_ms: None,
            clear_generation: 0,
            last_error: Some("secret stderr".to_owned()),
            created_at_ms: 1,
            updated_at_ms: 1,
            killed_at_ms: None,
        }
    }

    #[test]
    fn worker_status_redacts_peer_initial_prompt_and_private_fields() {
        let caller = sample_member("mem-1", "alpha", "coordinator", "main");
        let peer = sample_member("mem-2", "beta", "coordinator", "secret-ch");
        let visible: BTreeSet<&str> = caller.channels.iter().map(String::as_str).collect();
        let redacted = redact_member_for_worker(&caller, &visible, peer);
        let serialized = serde_json::to_string(&redacted).unwrap();
        assert!(!serialized.contains("SECRET COORDINATOR FORK SNAPSHOT"));
        assert!(!serialized.contains("sess-mem-2"));
        assert!(!serialized.contains("/private/wt/mem-2"));
        assert!(!serialized.contains("acct-secret"));
        assert!(!serialized.contains("secret-ch"));
        assert!(!serialized.contains("secret stderr"));

        let swarm = SwarmRecord {
            swarm_id: "swm-1".to_owned(),
            coordinator_session_id: "coord-sess-secret".to_owned(),
            owner_user_id: "owner-secret".to_owned(),
            provider_account_id: "acct-secret".to_owned(),
            runtime_machine_id: "machine-rt-secret".to_owned(),
            target_machine_id: "machine-tgt-secret".to_owned(),
            title: "Test Swarm".to_owned(),
            state: SwarmState::Active,
            write_fence: false,
            plan_json: serde_json::json!({
                "groups": [
                    { "name": "visible", "channel": "main" },
                    { "name": "hidden", "channel": "secret-ch" }
                ]
            })
            .to_string(),
            next_message_seq: 1,
            coordinator_last_post_seq: 0,
            coordinator_wake_generation: 0,
            coordinator_last_wake_dispatched_at_ms: None,
            total_wakeups: 0,
            max_total_wakeups: 120,
            max_turns_per_member: 30,
            budget_notified_at_ms: None,
            budget_alert_override_used_at_ms: None,
            last_all_mention_at_ms: None,
            last_activity_at_ms: 1,
            last_stall_notified_seq: 0,
            clear_generation: 0,
            created_at_ms: 1,
            updated_at_ms: 1,
            closed_at_ms: None,
        };
        let redacted_swarm = redact_swarm_for_worker(swarm, &visible);
        let swarm_json = serde_json::to_string(&redacted_swarm).unwrap();
        assert!(!swarm_json.contains("coord-sess-secret"));
        assert!(!swarm_json.contains("owner-secret"));
        assert!(!swarm_json.contains("acct-secret"));
        assert!(!swarm_json.contains("machine-rt-secret"));
        assert!(!swarm_json.contains("machine-tgt-secret"));
        assert!(!swarm_json.contains("secret-ch"));
        assert!(swarm_json.contains("visible"));
    }
}
