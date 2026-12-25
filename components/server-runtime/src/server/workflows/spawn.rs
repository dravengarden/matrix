//! Workflow child agent spawning, model confirmation, turn prompt dispatch,
//! and independent 3-flag cleanup confirmation.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::acp::AgentCommand;
use crate::agent_model::Status;
use crate::core::{SessionMeta, SessionOrigin};
use crate::execution_environment::{BindingV1, ExecutionBinding, PreparationV1};
use crate::machine_protocol::MachineWorkspace;
use crate::machine_protocol::execution::{Action, Request, Response};
use crate::runtime_wire::WorkflowAgentLaunchPolicy;
use crate::store::workflows::{
    WorkflowAgentRecord, WorkflowAgentState, WorkflowAgentWorkspaceMode, WorkflowCleanupState,
};
use crate::supervisor::SessionOwner;

use super::super::AppState;
use super::{WorkflowError, now_ms};

const PREPARE_TIMEOUT: Duration = Duration::from_secs(60);
const MODEL_CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(200);

static CAPACITY_NOTIFIERS: OnceLock<Mutex<HashMap<String, Arc<Notify>>>> = OnceLock::new();

pub(crate) fn capacity_notify(runtime_machine_id: &str) -> Arc<Notify> {
    let map = CAPACITY_NOTIFIERS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    Arc::clone(
        guard
            .entry(runtime_machine_id.to_owned())
            .or_insert_with(|| Arc::new(Notify::new())),
    )
}

pub(crate) fn notify_machine_capacity(runtime_machine_id: &str) {
    let map = CAPACITY_NOTIFIERS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(n) = map.lock().get(runtime_machine_id).cloned() {
        n.notify_waiters();
    }
}

pub(crate) fn resolve_child_model(
    state: &AppState,
    parent_session_id: &str,
    requested: Option<&str>,
) -> Result<(String, bool), WorkflowError> {
    if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        // Fail closed unless the parent's live account-scoped model options
        // explicitly advertise `raw` as an allowed choice.
        let options = state
            .hub
            .persisted_config_options(parent_session_id)
            .ok_or_else(|| {
                WorkflowError::new(
                    "model_catalog_unavailable",
                    "cannot validate explicit child model before parent model choices are observed",
                )
            })?;
        let allowed = options
            .as_array()
            .and_then(|arr| {
                arr.iter()
                    .find(|opt| opt.get("id").and_then(Value::as_str) == Some("model"))
            })
            .and_then(|opt| opt.get("options").and_then(Value::as_array))
            .is_some_and(|choices| {
                choices
                    .iter()
                    .any(|c| c.get("value").and_then(Value::as_str) == Some(raw))
            });
        if !allowed {
            return Err(WorkflowError::new(
                "invalid_model",
                format!(
                    "requested child model {raw:?} is not in the parent account's allowed model choices"
                ),
            ));
        }
        return Ok((raw.to_owned(), true));
    }
    let inherited = state
        .hub
        .config_preferences(parent_session_id)
        .and_then(|prefs| {
            prefs
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    Ok((inherited, false))
}

async fn persist_workflow_agent_policy_before_register(
    state: &AppState,
    store: &crate::store::Store,
    agent: &WorkflowAgentRecord,
) -> Result<WorkflowAgentLaunchPolicy, WorkflowError> {
    let policy = WorkflowAgentLaunchPolicy {
        workflow_id: agent.workflow_id.clone(),
        agent_id: agent.agent_id.clone(),
        parent_session_id: agent.parent_session_id.clone(),
        role: agent.role.clone(),
        type_name: agent.type_name.clone(),
        enable_write_tools: agent.enable_write_tools,
        enable_mcp_tools: agent.enable_mcp_tools,
        system_prompt: agent.system_prompt.clone(),
    };
    policy
        .validate()
        .map_err(|e| WorkflowError::new("invalid_policy", e))?;
    let ident_val = json!({
        "workflow_id": policy.workflow_id,
        "parent_session_id": policy.parent_session_id,
        "agent_id": policy.agent_id,
    });
    let policy_val = serde_json::to_value(&policy)
        .map_err(|e| WorkflowError::new("storage_error", e.to_string()))?;
    store
        .put_setting(
            &format!(
                "{}{}",
                cowboy::core::settings_keys::SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
                agent.session_id
            ),
            &ident_val,
        )
        .await
        .map_err(|e| WorkflowError::new("storage_error", e.to_string()))?;
    store
        .put_setting(
            &format!(
                "{}{}",
                cowboy::core::settings_keys::SESSION_WORKFLOW_AGENT_POLICY_PREFIX,
                agent.session_id
            ),
            &policy_val,
        )
        .await
        .map_err(|e| WorkflowError::new("storage_error", e.to_string()))?;
    state
        .hub
        .set_workflow_agent_identity(&agent.session_id, policy.clone());
    Ok(policy)
}

async fn prepare_child_runtime_location(
    state: &AppState,
    parent_meta: &SessionMeta,
    agent: &WorkflowAgentRecord,
) -> Result<crate::execution_environment::RuntimeLocation, WorkflowError> {
    let Response::RuntimePrepared { runtime: location } = state
        .machine_control
        .execution_request(
            &parent_meta.machine_id,
            Request {
                service_id: state.service_id.clone(),
                machine_id: parent_meta.machine_id.clone(),
                action: Action::PrepareRuntime {
                    session_id: agent.session_id.clone(),
                },
            },
        )
        .await
        .map_err(|e| WorkflowError::new("runtime_prepare_failed", e))?
    else {
        return Err(WorkflowError::new(
            "runtime_prepare_failed",
            "runtime Machine could not prepare private workflow child entry",
        ));
    };
    Ok(location)
}

fn seed_child_workspace_context(
    state: &AppState,
    parent_meta: &SessionMeta,
    agent: &WorkflowAgentRecord,
) {
    let ws_ctx = crate::session_context::Context {
        workspace_base: Some(parent_meta.id.clone()),
        workspace_include_uncommitted: Some(
            agent.workspace_mode != WorkflowAgentWorkspaceMode::Share,
        ),
        ..Default::default()
    };
    if let Ok(val) = serde_json::to_value(&ws_ctx) {
        state.hub.set_setting(
            format!(
                "{}{}",
                cowboy::core::settings_keys::SESSION_CONTEXT_PREFIX,
                agent.session_id
            ),
            val,
        );
    }
}

pub(crate) async fn prepare_workflow_agent_session(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    parent_meta: &SessionMeta,
    parent_binding: &BindingV1,
    agent: &WorkflowAgentRecord,
    explicit_model_requested: bool,
) -> Result<BindingV1, WorkflowError> {
    if !state
        .machine_control
        .worker_supports_workflow_policy(&parent_meta.machine_id)
    {
        return Err(WorkflowError::new(
            "worker_upgrade_required",
            "Runtime Machine active worker does not support --workflow-agent-policy",
        ));
    }
    let policy = persist_workflow_agent_policy_before_register(state, store, agent).await?;
    let runtime_location = prepare_child_runtime_location(state, parent_meta, agent).await?;

    // Every remote workflow child — including read-only `inherit` — prepares its
    // own Target execution contract & keeper via `PreparationV1` (identical to
    // Swarm workers) so `Action::Call` and `Action::Close` validate strictly
    // against `child_session_id` without ever sharing or closing the parent's
    // Target keeper. `inherit` and `branch` seed from the parent including
    // uncommitted edits; `share` starts clean from committed HEAD.
    let intent = PreparationV1 {
        schema: 1,
        phase: "preparing".to_owned(),
        runtime: runtime_location.clone(),
        machine_id: parent_binding.environment.machine_id.clone(),
        workspace_id: parent_binding.workspace.id.clone(),
        source_path: parent_binding.workspace.source_path.clone(),
        executor_digest: parent_binding.environment.executor_digest.clone(),
    };
    intent
        .validate()
        .map_err(|e| WorkflowError::new("invalid_preparation", e))?;
    seed_child_workspace_context(state, parent_meta, agent);
    let initial_binding = ExecutionBinding::from_record(
        serde_json::to_value(&intent)
            .map_err(|e| WorkflowError::new("invalid_preparation", e.to_string()))?,
    );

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
            &agent.session_id,
            &parent_meta.provider,
            Some(runtime_location.cwd.clone()),
            SessionOrigin::Api,
            false,
            crate::supervisor::SessionPlacement {
                machine_id: &parent_meta.machine_id,
                workspace: Some(&ws_ref),
                execution_binding: Some(&initial_binding),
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
        .map_err(|e| WorkflowError::new("worker_registration_failed", e))?;

    Box::pin(crate::server::agents::policy::register_child(
        state,
        registration,
        parent_meta,
    ))
    .await
    .map_err(|e| WorkflowError::new("worker_registration_failed", e))?;

    state
        .hub
        .set_workflow_agent_identity(&agent.session_id, policy);

    if !agent.model.trim().is_empty() {
        state
            .hub
            .set_config_preference(
                &agent.session_id,
                "model".to_owned(),
                Value::String(agent.model.clone()),
            )
            .map_err(|e| WorkflowError::new("invalid_model", e))?;
    }

    let still_starting = store
        .workflow_agent_by_id(&agent.agent_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|rec| rec.state == WorkflowAgentState::Starting);
    if !still_starting {
        return Err(WorkflowError::new(
            "agent_aborted",
            "workflow child agent was stopped before workspace preparation started",
        ));
    }

    super::super::execution::sessions::schedule(state, &agent.session_id);
    let binding = await_worker_binding(state, &agent.session_id).await?;
    await_start(state, store, agent).await?;

    if explicit_model_requested && !agent.model.trim().is_empty() {
        state
            .supervisor
            .send(
                &agent.session_id,
                AgentCommand::SetConfigOption {
                    config_id: "model".to_owned(),
                    value: Value::String(agent.model.clone()),
                },
            )
            .map_err(|e| WorkflowError::new("model_switch_failed", e))?;
        await_model_confirmed(state, &agent.session_id, &agent.model).await?;
    }

    Ok(binding)
}

/// While the Controller crashes in a loop, and then until its turn, the worker
/// waits. The child shows why.
async fn await_start(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    agent: &WorkflowAgentRecord,
) -> Result<(), WorkflowError> {
    let child = agent.session_id.as_str();
    while let Some(reason) =
        super::super::provider_accounts::controls::start_held(&state.accounts, child, true)
    {
        super::super::session_maintenance::wait(&state.hub, child, reason);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let record = store.workflow_agent_by_id(&agent.agent_id).await;
        if let Ok(record) = record
            && !record.is_some_and(|record| {
                matches!(
                    record.state,
                    WorkflowAgentState::Starting | WorkflowAgentState::Running
                )
            })
        {
            return Err(WorkflowError::new(
                "agent_aborted",
                "workflow child agent was stopped before its worker started",
            ));
        }
    }
    Ok(())
}

async fn await_worker_binding(
    state: &AppState,
    session_id: &str,
) -> Result<BindingV1, WorkflowError> {
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    loop {
        if let Some(info) = state.hub.session_info(session_id) {
            if let Some(binding) = info
                .meta
                .execution_binding
                .as_ref()
                .and_then(|b| b.decode().ok())
            {
                return Ok(binding);
            }
            if info.meta.status == Status::Crashed {
                return Err(WorkflowError::new(
                    "workspace_prepare_failed",
                    "workflow child workspace preparation failed",
                ));
            }
        }
        if Instant::now() >= deadline {
            return Err(WorkflowError::new(
                "workspace_prepare_timeout",
                "timed out waiting for workflow child workspace preparation",
            ));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn await_model_confirmed(
    state: &AppState,
    session_id: &str,
    target_model: &str,
) -> Result<(), WorkflowError> {
    let deadline = Instant::now() + MODEL_CONFIRM_TIMEOUT;
    loop {
        if let Some(options) = state.hub.persisted_config_options(session_id)
            && let Some(arr) = options.as_array()
            && arr.iter().any(|opt| {
                opt.get("id").and_then(Value::as_str) == Some("model")
                    && opt.get("currentValue").and_then(Value::as_str) == Some(target_model)
            })
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(WorkflowError::new(
                "model_switch_unconfirmed",
                format!("workflow child worker did not confirm requested model {target_model:?}"),
            ));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Format and dispatch one authenticated turn prompt to a workflow child agent.
pub(crate) async fn dispatch_agent_turn(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    agent: &WorkflowAgentRecord,
    prompt: &str,
    standing_prompt: Option<&str>,
) -> Result<(), WorkflowError> {
    let turn_token = agent
        .active_turn_token
        .as_deref()
        .ok_or_else(|| WorkflowError::new("missing_turn_token", "active turn token missing"))?;
    let mut text = format!(
        "<cowboy_workflow_turn workflow_id=\"{}\" agent_id=\"{}\" turn_seq=\"{}\" token=\"{}\">\n",
        agent.workflow_id, agent.agent_id, agent.active_turn_seq, turn_token
    );
    if let Some(role) = agent.role.as_deref().filter(|s| !s.is_empty()) {
        text.push_str(&format!("Role: {role}\n"));
    }
    if agent.active_turn_seq == 1
        && let Some(sys) = agent.system_prompt.as_deref().filter(|s| !s.is_empty())
    {
        text.push_str("Agent definition instructions:\n");
        text.push_str(sys);
        text.push('\n');
    }
    if let Some(sp) = standing_prompt.filter(|s| !s.is_empty()) {
        text.push_str("Standing instructions:\n");
        text.push_str(sp);
        text.push('\n');
    }
    if !agent.enable_write_tools {
        text.push_str(
            "Workspace access: READ-ONLY (`workspace=\"inherit\"`). Do not attempt file edits or mutating shell commands.\n",
        );
    } else {
        text.push_str(
            "Workspace access: WRITABLE isolated worktree. Before calling Finish, you MUST commit all changes cleanly to git and call the `Finish` tool so your verified HEAD commit can be handed back to the workflow.\n",
        );
    }
    if let Some(schema_json) = agent.active_schema_json.as_deref() {
        text.push_str(&format!(
            "REQUIRED OUTPUT: You MUST call the `Finish` tool with a `result` value strictly matching this JSON Schema (canonical JSON <= 240 KiB):\n{schema_json}\n"
        ));
    } else if agent.enable_write_tools {
        text.push_str(
            "REQUIRED OUTPUT: You MUST call the `Finish` tool with your `result` after committing all worktree changes.\n",
        );
    } else {
        text.push_str(
            "Call the `Finish` tool with your structured or text `result` when done (or reply concisely).\n",
        );
    }
    text.push_str("</cowboy_workflow_turn>\n\n");
    text.push_str(prompt);

    await_start(state, store, agent).await?;
    let command_id = format!("wf-turn-{}-{}", agent.agent_id, agent.active_turn_seq);
    let worker_epoch = state.supervisor.active_worker_epoch(&agent.session_id);
    let claimed = store
        .record_workflow_agent_dispatch(
            (&agent.agent_id, &agent.session_id),
            agent.active_turn_seq,
            &command_id,
            worker_epoch.as_deref(),
            state.hub.last_event_seq(&agent.session_id),
            now_ms(),
        )
        .await
        .map_err(|e| WorkflowError::new("storage_error", e.to_string()))?;
    if !claimed {
        return Err(WorkflowError::new(
            "turn_cancelled",
            "workflow agent turn was cancelled or fenced before prompt dispatch",
        ));
    }

    state
        .supervisor
        .send(
            &agent.session_id,
            AgentCommand::Prompt(
                vec![agent_client_protocol::v1::schema::ContentBlock::from(text)],
                Some(command_id),
                None,
            ),
        )
        .map_err(|e| WorkflowError::new("dispatch_failed", e))?;
    Ok(())
}

/// Independent 3-flag cleanup confirmation (Runtime worker exit, Target
/// worktree/keeper close, and durable session soft-delete) for a stopping or
/// failed workflow child agent. Returns `true` iff all 3 flags are confirmed.
pub async fn cleanup_workflow_agent(state: &Arc<AppState>, agent: &WorkflowAgentRecord) -> bool {
    let Some(store) = state.store.as_ref() else {
        return false;
    };
    cleanup_workflow_agent_parts(
        store,
        &state.machine_control,
        &state.supervisor,
        &state.hub,
        &state.service_id,
        agent,
    )
    .await
}

/// Confirm all three cleanup dimensions (Target, Runtime, durable soft-delete)
/// for one workflow child agent using explicit component handles so callers
/// without `&Arc<AppState>` (e.g. session deletion tasks) can confirm cleanup.
pub(crate) async fn cleanup_workflow_agent_parts(
    store: &crate::store::Store,
    machine_control: &crate::machine_control::MachineControl,
    supervisor: &crate::supervisor::Supervisor,
    hub: &crate::core::Hub,
    service_id: &str,
    agent: &WorkflowAgentRecord,
) -> bool {
    if agent.cleanup_state == WorkflowCleanupState::Confirmed {
        return true;
    }
    let _ = supervisor.send(&agent.session_id, AgentCommand::Cancel);

    // 1. Target cleanup: every workflow child (`inherit`, `share`, `branch`)
    //    owns its own Target preparation/keeper keyed by `agent.session_id` and
    //    must confirm `Action::Close` / `Action::AbandonPreparation` cleanly.
    //    If the child session is already absent from Hub (e.g. failed before
    //    registration or already removed after a prior close), confirm only if
    //    no live session record remains.
    let target_confirmed = if agent.target_cleanup_confirmed {
        true
    } else if let Some(info) = hub.session_info(&agent.session_id) {
        close_child_target_binding_parts(
            machine_control,
            hub,
            service_id,
            &agent.session_id,
            &info.meta,
        )
        .await
    } else {
        true
    };

    // 2. Runtime worker shutdown: stop the Runtime worker and positively wait
    //    until the supervisor reports no live worker for this child session.
    let runtime_confirmed = if agent.runtime_cleanup_confirmed {
        true
    } else {
        supervisor.delete_session(&agent.session_id);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if !supervisor.has_live_worker(&agent.session_id) {
                break true;
            }
            if tokio::time::Instant::now() >= deadline {
                break false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };

    // 3. Durable soft-delete: remove from Hub and commit `sessions.deleted_at`
    //    only after Runtime and Target cleanup are both confirmed.
    let session_soft_deleted = if agent.session_soft_deleted {
        true
    } else if runtime_confirmed && target_confirmed {
        hub.delete_session(&agent.session_id);
        store.delete_session(&agent.session_id).await.is_ok()
    } else {
        false
    };

    if let Ok(Some(out)) = store
        .update_workflow_agent_cleanup_flags(
            &agent.agent_id,
            runtime_confirmed,
            target_confirmed,
            session_soft_deleted,
            None,
            now_ms(),
        )
        .await
    {
        if out.agent.cleanup_state == WorkflowCleanupState::Confirmed {
            notify_machine_capacity(&agent.runtime_machine_id);
        }
        if out.workflow_confirmed
            && let Ok(Some(wf)) = store.get_workflow_by_id(&agent.workflow_id).await
        {
            hub.broadcast_workflow_updated(&wf.parent_session_id, &wf.workflow_id, wf.state.code());
        }
        return out.agent.cleanup_state == WorkflowCleanupState::Confirmed;
    }
    false
}

async fn close_child_target_binding_parts(
    machine_control: &crate::machine_control::MachineControl,
    hub: &crate::core::Hub,
    service_id: &str,
    session_id: &str,
    meta: &SessionMeta,
) -> bool {
    let maybe_action = match meta.execution_binding.as_ref() {
        None => return true,
        Some(record) => {
            if let Some(preparation) = record.preparation() {
                (
                    preparation.machine_id.clone(),
                    Action::AbandonPreparation {
                        session_id: session_id.to_owned(),
                        preparation: Box::new(preparation),
                    },
                )
            } else if let Ok(binding) = record.decode() {
                (
                    binding.environment.machine_id.clone(),
                    Action::Close {
                        session_id: session_id.to_owned(),
                        binding: Box::new(binding),
                    },
                )
            } else {
                // Fail closed on undecodable execution_binding.
                return false;
            }
        }
    };
    hub.set_closing(session_id, true);
    let (machine, action) = maybe_action;
    let request = Request {
        service_id: service_id.to_owned(),
        machine_id: machine.clone(),
        action,
    };
    let closed = matches!(
        machine_control.execution_request(&machine, request).await,
        Ok(Response::Closed)
    );
    if !closed {
        hub.set_closing(session_id, false);
    }
    closed
}

fn branch_from_repository_snapshot(
    snapshot: crate::code_review::GitRepositorySnapshot,
) -> Option<String> {
    snapshot
        .target
        .and_then(|target| target.branch)
        .or_else(|| {
            snapshot
                .worktrees
                .into_iter()
                .find(|wt| wt.current)
                .and_then(|wt| wt.branch)
        })
        .filter(|branch| !branch.trim().is_empty())
}

/// Observe the actual checked-out Git branch of a prepared workflow child
/// worktree through its session code scope rather than guessing a prefix.
/// Falls back to any already-recorded `existing_branch` (never fabricating an
/// unverified branch across mixed Controller/Machine generations).
pub(crate) async fn resolve_prepared_agent_branch(
    state: &Arc<AppState>,
    mode: WorkflowAgentWorkspaceMode,
    session_id: &str,
    cwd: &str,
    existing_branch: Option<&str>,
) -> Option<String> {
    if mode == WorkflowAgentWorkspaceMode::Inherit {
        return None;
    }
    let observed = observe_session_worktree_branch(state, session_id, cwd).await;
    if observed.is_some() {
        return observed;
    }
    existing_branch
        .map(str::trim)
        .filter(|branch| !branch.is_empty())
        .map(ToOwned::to_owned)
}

async fn observe_session_worktree_branch(
    state: &Arc<AppState>,
    session_id: &str,
    cwd: &str,
) -> Option<String> {
    let scope = state
        .hub
        .session_code_scope(session_id)
        .and_then(|session| {
            state
                .machine_control
                .session_read_scope(&state.service_id, session)
        });
    if let Some(scope) = scope {
        match state
            .machine_control
            .code_request_in_session(
                &scope,
                crate::code_adapter::CodeOperation::Repository { after: None },
            )
            .await
        {
            Ok(Some(value)) => {
                if let Ok(crate::code_adapter::CodeAdapterResponse::Repository(snapshot)) =
                    serde_json::from_value(value)
                {
                    return branch_from_repository_snapshot(snapshot);
                }
                return None;
            }
            Ok(None) => {}
            Err(_) => return None,
        }
    }
    let cwd = cwd.to_owned();
    tokio::task::spawn_blocking(move || {
        use crate::code_review::CodeProvider as _;
        crate::code_review::LocalCodeProvider::new(cwd)
            .repository(None)
            .ok()
            .and_then(branch_from_repository_snapshot)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod branch_resolution_tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[tokio::test]
    async fn resolve_prepared_agent_branch_reads_actual_legacy_and_canonical_head_branches() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let repo = tempfile::TempDir::new().unwrap();
        git(repo.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(repo.path().join("README.md"), "hi\n").unwrap();
        git(repo.path(), &["add", "README.md"]);
        git(repo.path(), &["commit", "-q", "-m", "init"]);

        // Legacy Machine created a non-canonical prefixed branch: must record actual branch, never guessed canonical.
        let legacy_branch = "legacy-peer/sess-legacy".to_owned();
        git(repo.path(), &["checkout", "-qb", &legacy_branch]);
        let cwd = repo.path().to_string_lossy().into_owned();
        assert_eq!(
            resolve_prepared_agent_branch(
                state,
                WorkflowAgentWorkspaceMode::Branch,
                "sess-legacy",
                &cwd,
                None,
            )
            .await,
            Some(legacy_branch.clone())
        );

        // Inherit mode always returns None.
        assert_eq!(
            resolve_prepared_agent_branch(
                state,
                WorkflowAgentWorkspaceMode::Inherit,
                "sess-legacy",
                &cwd,
                Some(&legacy_branch),
            )
            .await,
            None
        );

        // Upgraded Machine created canonical matrix/ branch.
        git(repo.path(), &["checkout", "-qb", "matrix/sess-canon"]);
        assert_eq!(
            resolve_prepared_agent_branch(
                state,
                WorkflowAgentWorkspaceMode::Share,
                "sess-canon",
                &cwd,
                None,
            )
            .await,
            Some("matrix/sess-canon".to_owned())
        );

        // Unreadable / non-git directory never guesses a branch; preserves recorded branch only.
        let non_git = tempfile::TempDir::new().unwrap();
        let non_git_cwd = non_git.path().to_string_lossy().into_owned();
        assert_eq!(
            resolve_prepared_agent_branch(
                state,
                WorkflowAgentWorkspaceMode::Branch,
                "sess-missing",
                &non_git_cwd,
                None,
            )
            .await,
            None
        );
        assert_eq!(
            resolve_prepared_agent_branch(
                state,
                WorkflowAgentWorkspaceMode::Branch,
                "sess-missing",
                &non_git_cwd,
                Some(&legacy_branch),
            )
            .await,
            Some(legacy_branch)
        );
    }
}
