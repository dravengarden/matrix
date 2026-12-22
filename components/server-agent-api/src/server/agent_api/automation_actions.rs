//! Cowboy MCP `automations` domain and closed `automation_run` grant
//! enforcement (`docs/automations.md` §4.4, §6).
//!
//! Default-deny policy for sessions with `ExecutionBinding::automation_run()`
//! (or any malformed binding declaring `phase == "automation_run"`):
//! - `cowboy_read`: denied unless explicitly granted via the approved revision's
//!   `agent.cowboy_read_scopes` (`"session"`, `"models"`, `"usage"`, `"machines"`)
//!   or `api.help("automations")`.
//! - `cowboy_execute`: denied except `automations.report_outcome` (bound to own
//!   `run_id` + `active_turn_id`) and `receipts.get(domain = "automations")`.
//!
//! Ordinary sessions may inspect Automations (with bounded/windowed revision
//! summaries), validate specs, stage `pending_approval` revisions (same Machine,
//! never auto-approving), pause (same Machine), trigger same-Machine `run_now`,
//! and `mark_seen`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use super::super::AppState;
use super::super::automations::{ServicePolicy, api, now_ms};
use super::ActionError;
use super::actions::document_owner;
use crate::automations::capture::{build_canonical_bundle, read_regular_tree_under};
use crate::automations::spec::AutomationSpecV1;
use crate::automations::{AutomationOutcomeV1, sha256_prefixed};
use crate::core::SessionMeta;
use crate::execution_environment::{AUTOMATION_RUN_BINDING_PHASE, AutomationRunV1};
use crate::machine_protocol::AUTOMATION_EXECUTION_PROTOCOL_VERSION;
use crate::machine_protocol::execution::{
    Action as ExecAction, Request as ExecRequest, Response as ExecResponse,
};
use crate::store::automations::{AutomationRevisionRecord, CallerMachinePlacement};

enum BindingCheck {
    Ordinary,
    Valid(Box<AutomationRunV1>),
    Malformed,
}

fn inspect_automation_binding(meta: &SessionMeta) -> BindingCheck {
    let Some(binding) = meta.execution_binding.as_ref() else {
        return BindingCheck::Ordinary;
    };
    let is_auto_phase =
        binding.record().get("phase").and_then(Value::as_str) == Some(AUTOMATION_RUN_BINDING_PHASE);
    if !is_auto_phase {
        return BindingCheck::Ordinary;
    }
    match binding.automation_run() {
        Some(run) if run.validate().is_ok() => BindingCheck::Valid(Box::new(run)),
        _ => BindingCheck::Malformed,
    }
}

/// Default-deny `cowboy_read` gate for `automation_run` sessions (and malformed
/// `phase == "automation_run"` bindings).
pub(super) async fn enforce_read_scope(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    op: &str,
    args: &Value,
) -> Result<(), String> {
    let binding = match inspect_automation_binding(meta) {
        BindingCheck::Ordinary => return Ok(()),
        BindingCheck::Malformed => return Err("automation_scope_denied".to_owned()),
        BindingCheck::Valid(run) => run,
    };
    if op == "api.help" {
        let topic = args.get("topic").and_then(Value::as_str).unwrap_or("");
        if topic == "automations" || topic.starts_with("automations.") {
            return Ok(());
        }
    }
    let Some(store) = state.automations.ledger() else {
        return Err("automation_scope_denied".to_owned());
    };
    let revision = store
        .get_automation_revision(&binding.revision_id)
        .await
        .map_err(|_| "automation_scope_denied".to_owned())?
        .ok_or_else(|| "automation_scope_denied".to_owned())?;
    let spec: AutomationSpecV1 = serde_json::from_str(&revision.canonical_config_json)
        .map_err(|_| "automation_scope_denied".to_owned())?;

    let allowed = match op {
        "models.resolve" => spec.agent.cowboy_read_scopes.iter().any(|s| s == "models"),
        "api.help" => {
            let topic = args.get("topic").and_then(Value::as_str).unwrap_or("");
            (topic == "models" || topic.starts_with("models."))
                && spec.agent.cowboy_read_scopes.iter().any(|s| s == "models")
        }
        "session.info" | "session.usage" | "session.events" | "session.history" => {
            spec.agent.cowboy_read_scopes.iter().any(|s| s == "session")
        }
        "accounts.usage" => {
            spec.agent.cowboy_read_scopes.iter().any(|s| s == "usage")
                && revision.provider_account_id.as_deref()
                    == args.get("account_id").and_then(Value::as_str)
        }
        "machines.read" => {
            let requested = args
                .get("id")
                .or_else(|| args.get("machine"))
                .or_else(|| args.get("machine_id"))
                .and_then(Value::as_str);
            spec.agent
                .cowboy_read_scopes
                .iter()
                .any(|s| s == "machines")
                && requested.is_some_and(|m| {
                    m == binding.execution_machine_id || m == binding.runtime_machine_id
                })
        }
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err("automation_scope_denied".to_owned())
    }
}

/// Default-deny `cowboy_execute` gate for `automation_run` sessions.
pub(super) fn enforce_action_scope(
    meta: &SessionMeta,
    action: &str,
    args: &Value,
) -> Result<(), &'static str> {
    match inspect_automation_binding(meta) {
        BindingCheck::Ordinary => return Ok(()),
        BindingCheck::Malformed => return Err("automation_scope_denied"),
        BindingCheck::Valid(_) => {}
    }
    let allowed = action == "automations.report_outcome"
        || (action == "receipts.get"
            && args.get("domain").and_then(Value::as_str) == Some("automations"));
    if allowed {
        Ok(())
    } else {
        Err("automation_scope_denied")
    }
}

fn revision_summary(rev: &AutomationRevisionRecord) -> Value {
    let file_keys: Vec<String> =
        serde_json::from_str::<BTreeMap<String, String>>(&rev.pinned_files_json)
            .map(|m| m.into_keys().collect())
            .unwrap_or_default();
    json!({
        "id": rev.id,
        "revision_seq": rev.revision_seq,
        "approval_status": rev.approval_status,
        "definition_digest": rev.definition_digest,
        "bundle_definition_digest": rev.bundle_definition_digest,
        "context_tree_digest": rev.context_tree_digest,
        "bundle_bytes": rev.bundle_bytes,
        "execution_machine_id": rev.execution_machine_id,
        "runtime_machine_id": rev.runtime_machine_id,
        "workspace_id": rev.workspace_id,
        "execution_profile": rev.execution_profile,
        "provider_id": rev.provider_id,
        "provider_account_id": rev.provider_account_id,
        "files": file_keys,
        "created_at_ms": rev.created_at_ms,
    })
}

fn window_text(text: &str, offset: usize, chars: usize) -> Value {
    let bounded_chars = chars.clamp(1, 4_000);
    let total = text.chars().count();
    let slice: String = text.chars().skip(offset).take(bounded_chars).collect();
    let taken = slice.chars().count();
    let next = if offset + taken < total {
        Some(offset + taken)
    } else {
        None
    };
    json!({
        "text": slice,
        "range": { "offset": offset, "next": next, "total": total }
    })
}

/// Read operations for `cowboy.automations.*` (bounded to fit 16 KiB reply budget).
pub(super) async fn read(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let owner = document_owner(&state.hub, state.store.as_ref(), meta)
        .await
        .map_err(str::to_owned)?;
    let ledger = state.automations.ledger();
    let ledger = ledger.ok_or_else(|| "unavailable".to_owned());
    match op {
        "automations.list" => {
            let include_archived = args
                .get("include_archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let policy = ServicePolicy::from_state(state);
            let automations = state
                .automations
                .rows(&owner, include_archived)
                .await
                .map_err(|_| "unavailable".to_owned())?;
            Ok(json!({
                "enabled": policy.enabled,
                "colocated_trusted_unattended_enabled": state.allow_colocated_trusted_unattended,
                "automations": automations,
            }))
        }
        "automations.get" => {
            let store = ledger?;
            let id_or_slug = args
                .get("id")
                .or_else(|| args.get("automation"))
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let auto = store
                .get_automation(&owner, id_or_slug)
                .await
                .map_err(|_| "unavailable".to_owned())?
                .ok_or_else(|| "not_found".to_owned())?;
            let active = match auto.active_revision_id.as_deref() {
                Some(id) => store.get_automation_revision(id).await.ok().flatten(),
                None => None,
            };
            let pending = match auto.pending_revision_id.as_deref() {
                Some(id) => store.get_automation_revision(id).await.ok().flatten(),
                None => None,
            };
            let runs = store
                .list_automation_runs(&auto.id, 10)
                .await
                .unwrap_or_default();

            let file_window = if let Some(file_key) = args.get("file").and_then(Value::as_str) {
                let offset = args
                    .get("offset")
                    .and_then(Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(0);
                let chars = args
                    .get("chars")
                    .and_then(Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(2_000);
                let rev = pending.as_ref().or(active.as_ref());
                rev.and_then(|r| {
                    serde_json::from_str::<BTreeMap<String, String>>(&r.context_files_json)
                        .ok()
                        .and_then(|map| map.get(file_key).cloned())
                        .map(|text| json!({ "file": file_key, "window": window_text(&text, offset, chars) }))
                })
            } else {
                None
            };

            let mut result = json!({
                "automation": auto,
                "active_revision_summary": active.as_ref().map(revision_summary),
                "pending_revision_summary": pending.as_ref().map(revision_summary),
                "recent_runs": runs,
                "file_window": file_window,
            });
            for (key, revision) in [
                (
                    "automation",
                    auto.active_revision_id
                        .as_deref()
                        .or(auto.pending_revision_id.as_deref()),
                ),
                (
                    "active_revision_summary",
                    auto.active_revision_id.as_deref(),
                ),
                (
                    "pending_revision_summary",
                    auto.pending_revision_id.as_deref(),
                ),
            ] {
                api::agent_binding::annotate(store, &owner, revision, &mut result[key]).await;
            }
            Ok(result)
        }
        "automations.runs" => {
            let store = ledger?;
            let id_or_slug = args
                .get("id")
                .or_else(|| args.get("automation"))
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20);
            let auto = store
                .get_automation(&owner, id_or_slug)
                .await
                .map_err(|_| "unavailable".to_owned())?
                .ok_or_else(|| "not_found".to_owned())?;
            let runs = store
                .list_automation_runs(&auto.id, limit.clamp(1, 50))
                .await
                .map_err(|_| "unavailable".to_owned())?;
            Ok(json!({ "automation_id": auto.id, "runs": runs }))
        }
        "automations.run_detail" => {
            let store = ledger?;
            let run_id = args
                .get("id")
                .or_else(|| args.get("run_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let run = store
                .get_automation_run(run_id)
                .await
                .map_err(|_| "unavailable".to_owned())?
                .filter(|r| r.owner_user_id == owner)
                .ok_or_else(|| "not_found".to_owned())?;
            Ok(json!({ "run": run }))
        }
        "automations.triage" => {
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(25);
            let items = state
                .automations
                .triage(&owner, true, limit.clamp(1, 50))
                .await
                .map_err(|_| "unavailable".to_owned())?;
            Ok(json!({ "items": items, "unread_count": items.len() }))
        }
        _ => Err("unknown_operation".to_owned()),
    }
}

/// Capture an Automation context directory strictly on the caller's execution
/// Machine: remote sessions execute `CaptureAutomationBundle` over Machine
/// Protocol 60 (never touching the Controller's filesystem), while Controller-
/// local sessions confine reads beneath `state.supervisor.workspace_root()`.
async fn capture_dir_on_caller_machine(
    state: &AppState,
    meta: &SessionMeta,
    dir: &str,
) -> Result<BTreeMap<String, String>, &'static str> {
    let placement = caller_machine_placement(meta);
    if placement.execution_machine_id == "local" {
        let local_root = std::fs::canonicalize(state.supervisor.workspace_root())
            .map_err(|_| "workspace_not_enrolled")?;
        let canon_cwd = std::fs::canonicalize(&meta.cwd).map_err(|_| "workspace_not_enrolled")?;
        if !canon_cwd.starts_with(&local_root) {
            return Err("workspace_not_enrolled");
        }
        return read_regular_tree_under(&canon_cwd, Path::new(dir))
            .map_err(|_| "invalid_automation_bundle");
    }
    if !state.machine_control.machine_supports(
        &placement.execution_machine_id,
        AUTOMATION_EXECUTION_PROTOCOL_VERSION,
    ) {
        return Err("machine_protocol_unsupported");
    }
    let resp = state
        .machine_control
        .execution_request(
            &placement.execution_machine_id,
            ExecRequest {
                service_id: state.service_id.clone(),
                machine_id: placement.execution_machine_id.clone(),
                action: ExecAction::CaptureAutomationBundle {
                    base_cwd: meta.cwd.clone(),
                    relative_dir: dir.to_owned(),
                },
            },
        )
        .await
        .map_err(|_| "machine_unavailable")?;
    match resp {
        ExecResponse::AutomationBundle { files } => Ok(files),
        ExecResponse::AutomationRefused { code } if code == "workspace_not_enrolled" => {
            Err("workspace_not_enrolled")
        }
        _ => Err("invalid_automation_bundle"),
    }
}

/// Validate a spec or workspace-relative context directory (`automations.check`).
pub(super) async fn execute_check(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: Value,
) -> Result<Value, ActionError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct CheckInput {
        #[serde(default)]
        spec: Option<AutomationSpecV1>,
        #[serde(default)]
        dir: Option<String>,
    }
    let input: CheckInput = serde_json::from_value(args).map_err(ActionError::from)?;
    let policy = ServicePolicy::from_state(state).validation_policy();
    if let Some(dir) = input.dir {
        let files = capture_dir_on_caller_machine(state, meta, &dir).await?;
        let bundle =
            build_canonical_bundle(files, policy).map_err(|_| "invalid_automation_bundle")?;
        return Ok(json!({
            "schema": 1,
            "state": "ok",
            "value": {
                "valid": true,
                "diagnostics": [],
                "definition_digest": bundle.definition_digest,
                "context_tree_digest": bundle.context_tree_digest,
                "file_count": bundle.files.len(),
                "bundle_bytes": bundle.bundle_bytes,
            }
        }));
    }
    let spec = input
        .spec
        .ok_or_else(|| ActionError::argument("supply spec or dir"))?;
    let diags = spec.validate(policy);
    Ok(json!({
        "schema": 1,
        "state": "ok",
        "value": {
            "valid": diags.is_empty(),
            "diagnostics": diags,
        }
    }))
}

/// Mutating `automations.*` actions (require validated `operation` ID).
pub(super) async fn execute(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    action: &str,
    args: Value,
    operation: &str,
) -> Result<Value, ActionError> {
    if action == "automations.report_outcome" {
        return execute_report_outcome(state, meta, args)
            .await
            .map_err(Into::into);
    }
    if action == "automations.check" {
        return execute_check(state, meta, args).await;
    }
    let owner = document_owner(&state.hub, state.store.as_ref(), meta).await?;
    let scoped_op = format!("mcp:{}:{operation}", meta.id);
    let placement = caller_machine_placement(meta);
    match action {
        "automations.stage" => execute_stage(state, meta, &owner, placement, args, scoped_op).await,
        "automations.pause" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct PauseInput {
                automation: String,
            }
            let input: PauseInput = serde_json::from_value(args).map_err(ActionError::from)?;
            let (auto, replayed) = api::pause_inner(
                state,
                &owner,
                &input.automation,
                &scoped_op,
                Some(&placement),
            )
            .await
            .map_err(|(_, code, _)| code)?;
            Ok(json!({
                "schema": 1,
                "state": "ok",
                "value": { "status": "committed", "replayed": replayed, "automation": auto }
            }))
        }
        "automations.run_now" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct RunNowInput {
                automation: String,
            }
            let input: RunNowInput = serde_json::from_value(args).map_err(ActionError::from)?;
            let value = api::run_now_inner(
                state,
                &owner,
                &input.automation,
                &scoped_op,
                Some(placement),
            )
            .await
            .map_err(|(_, code, _)| code)?;
            Ok(json!({ "schema": 1, "state": "ok", "value": value }))
        }
        "automations.mark_seen" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct MarkSeenInput {
                automation: String,
                run_id: String,
            }
            let input: MarkSeenInput = serde_json::from_value(args).map_err(ActionError::from)?;
            let run = api::mark_seen_inner(state, &owner, &input.automation, &input.run_id)
                .await
                .map_err(|(_, code, _)| code)?;
            Ok(json!({ "schema": 1, "state": "ok", "value": { "run": run } }))
        }
        _ => Err("unknown_operation".into()),
    }
}

async fn execute_stage(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    owner: &str,
    placement: CallerMachinePlacement,
    args: Value,
    scoped_op: String,
) -> Result<Value, ActionError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct McpStageInput {
        #[serde(default)]
        agent_id: Option<String>,
        #[serde(default)]
        automation: Option<String>,
        /// Relative directory under caller's workspace root (preferred for large bundles > 32 KiB).
        #[serde(default)]
        dir: Option<String>,
        /// Inline files map (`automation.jsonc` + declared prompt file + scripts).
        #[serde(default)]
        files: BTreeMap<String, String>,
        #[serde(default)]
        spec: Option<AutomationSpecV1>,
        #[serde(default)]
        prompt_text: Option<String>,
        #[serde(default)]
        runtime_machine_id: Option<String>,
    }
    let input: McpStageInput = serde_json::from_value(args).map_err(ActionError::from)?;
    let files = if let Some(dir) = input.dir {
        let policy = ServicePolicy::from_state(state).validation_policy();
        let captured = capture_dir_on_caller_machine(state, meta, &dir).await?;
        let bundle =
            build_canonical_bundle(captured, policy).map_err(|_| "invalid_automation_bundle")?;
        bundle.files
    } else if !input.files.is_empty() {
        input.files
    } else {
        return Err(ActionError::argument("supply dir or non-empty files"));
    };
    let slug_hint = input
        .automation
        .clone()
        .or_else(|| input.spec.as_ref().map(|s| s.slug.clone()))
        .unwrap_or_default();
    let req = api::StageRequest {
        agent_id: input.agent_id,
        operation_id: scoped_op,
        slug: None,
        files,
        spec: input.spec,
        prompt_text: input.prompt_text,
        runtime_machine_id: input.runtime_machine_id,
    };
    let result = api::stage_inner(
        state,
        owner,
        &slug_hint,
        req,
        Some(meta.id.clone()),
        Some(placement),
    )
    .await
    .map_err(|(_, code, _)| code)?;
    Ok(json!({
        "schema": 1,
        "state": "ok",
        "value": {
            "status": "pending_approval",
            "automation_id": result.automation.id,
            "revision_id": result.revision.id,
            "definition_digest": result.revision.definition_digest,
            "bundle_definition_digest": result.revision.bundle_definition_digest,
            "context_tree_digest": result.revision.context_tree_digest,
            "replayed": result.replayed,
        }
    }))
}

async fn execute_report_outcome(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: Value,
) -> Result<Value, &'static str> {
    let BindingCheck::Valid(binding) = inspect_automation_binding(meta) else {
        return Err("automation_run_required");
    };
    let store = state.automations.ledger().ok_or("unavailable")?;
    let run = store
        .get_automation_run(&binding.run_id)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("not_found")?;
    if run.session_id.as_deref() != Some(meta.id.as_str()) {
        return Err("automation_scope_denied");
    }
    let turn_id = run.active_turn_id.as_deref().ok_or("invalid_state")?;
    let raw_bytes = serde_json::to_vec(&args).map_err(|_| "invalid_argument")?;
    let outcome = match AutomationOutcomeV1::parse_bounded(&raw_bytes) {
        Ok(valid) => valid,
        Err(err) => {
            // Persist durable malformed-attempt marker so TurnEnd settles as
            // `failed` (`malformed_outcome_payload`) rather than falling back to
            // `outcome.default_on_unparsed` (docs/automations.md §5.2).
            let _ = store
                .mark_automation_run_malformed_outcome(
                    &binding.run_id,
                    turn_id,
                    &err.to_string(),
                    now_ms(),
                )
                .await;
            return Err("malformed_outcome_payload");
        }
    };
    let outcome_json = serde_json::to_string(&outcome).map_err(|_| "invalid_argument")?;
    let artifacts_json = if outcome.artifacts.is_empty() {
        None
    } else {
        serde_json::to_string(&outcome.artifacts).ok()
    };
    let summary = (!outcome.summary_md.is_empty()).then_some(outcome.summary_md.as_str());
    let recorded = store
        .record_automation_run_report(&crate::store::automations::RecordRunReportInput {
            run_id: &binding.run_id,
            turn_id,
            headline: &outcome.headline,
            summary_md: summary,
            outcome_json: &outcome_json,
            artifacts_json: artifacts_json.as_deref(),
            now_ms: now_ms(),
        })
        .await
        .map_err(|_| "unavailable")?;
    if !recorded {
        return Err("invalid_state");
    }
    Ok(json!({
        "schema": 1,
        "state": "ok",
        "value": {
            "status": "recorded",
            "run_id": binding.run_id,
            "outcome": outcome.outcome,
            "digest": sha256_prefixed(outcome_json.as_bytes()),
        }
    }))
}

pub(super) async fn receipt(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    operation: &str,
) -> Result<Value, &'static str> {
    let owner = meta.owner_user_id.as_deref().ok_or("permission_denied")?;
    let store = state.automations.ledger().ok_or("unavailable")?;
    let scoped_op = format!("mcp:{}:{operation}", meta.id);
    let rec = store
        .get_automation_operation_receipt(owner, &scoped_op)
        .await
        .map_err(|_| "unavailable")?;
    let value = match rec {
        Some(r) => json!({
            "status": r.status,
            "action": r.action,
            "response": serde_json::from_str::<Value>(&r.response_json).unwrap_or(Value::Null),
        }),
        None => json!({ "status": "unknown" }),
    };
    Ok(json!({ "schema": 1, "state": "ok", "value": value }))
}

fn caller_machine_placement(meta: &SessionMeta) -> CallerMachinePlacement {
    let execution_machine_id = if let Some(binding) = meta.execution_binding.as_ref()
        && let Ok(decoded) = binding.decode()
    {
        decoded.environment.machine_id
    } else {
        meta.machine_id.clone()
    };
    CallerMachinePlacement {
        execution_machine_id,
        runtime_machine_id: meta.machine_id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::SessionOrigin;
    use crate::execution_environment::{AUTOMATION_RUN_BINDING_PHASE, ExecutionBinding};
    use cowboy_provider_sdk::AutomationRuntimeProfile;

    fn sample_automation_meta() -> SessionMeta {
        use crate::core::{Hub, SessionRegistration};
        let binding = AutomationRunV1 {
            schema: 1,
            phase: AUTOMATION_RUN_BINDING_PHASE.to_owned(),
            automation_id: "auto_1".to_owned(),
            run_id: "arun_1".to_owned(),
            revision_id: "arev_1".to_owned(),
            session_id: "asess_1".to_owned(),
            execution_machine_id: "hawk".to_owned(),
            runtime_machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_incarnation_id: "winc_1".to_owned(),
            cwd: "/srv/workspace".to_owned(),
            profile: AutomationRuntimeProfile::ReadOnlyV1,
            provider_generation_digest:
                "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
            target_executor_digest:
                "sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_owned(),
        };
        let hub = Hub::new();
        hub.create_session(SessionRegistration {
            id: "asess_1".to_owned(),
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: Default::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(ExecutionBinding::from_record(
                serde_json::to_value(binding).unwrap(),
            )),
            cwd: "/srv/workspace".to_owned(),
            title: "[Auto] test".to_owned(),
            origin: SessionOrigin::Api,
            system: false,
            owner_user_id: Some("u-1".to_owned()),
            owner_username: Some("draven".to_owned()),
        });
        hub.session_info("asess_1").unwrap().meta
    }

    #[test]
    fn automation_run_action_scope_is_strictly_default_deny() {
        let meta = sample_automation_meta();
        assert!(enforce_action_scope(&meta, "automations.report_outcome", &json!({})).is_ok());
        assert!(
            enforce_action_scope(&meta, "receipts.get", &json!({ "domain": "automations" }))
                .is_ok()
        );
        for denied in [
            "automations.stage",
            "automations.run_now",
            "automations.check",
            "calls.start",
            "control.apply",
        ] {
            assert_eq!(
                enforce_action_scope(&meta, denied, &json!({})),
                Err("automation_scope_denied")
            );
        }
        assert_eq!(
            enforce_action_scope(&meta, "receipts.get", &json!({ "domain": "calls" })),
            Err("automation_scope_denied")
        );

        // Malformed binding claiming phase == "automation_run" MUST fail closed too!
        let mut malformed = meta;
        malformed.execution_binding = Some(ExecutionBinding::from_record(json!({
            "phase": AUTOMATION_RUN_BINDING_PHASE,
            "broken": true
        })));
        assert_eq!(
            enforce_action_scope(&malformed, "automations.report_outcome", &json!({})),
            Err("automation_scope_denied")
        );
    }
}
