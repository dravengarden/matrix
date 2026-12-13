//! Authenticated HTTP routes and shared service operations for Cowboy Automations
//! (`docs/automations.md` §4-6).

pub mod agent_binding;
mod approval;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

pub use approval::{
    ChallengeRequest, ConsumeChallengeRequest, IntentRequest, approve, archive, create_challenge,
    create_intent, get_intent, reject, resume,
};

use super::super::{AppState, AuthenticatedProductRequest};
use super::{
    ServicePolicy, auth, broadcast_run_seen, is_colocated_placement, now_ms,
    resolve_authoritative_placement,
};
use crate::automations::capture::build_canonical_bundle;
use crate::automations::spec::{AutomationSpecV1, ExecutionProfile};
use crate::automations::{
    compute_placement_bound_definition_digest, compute_stage_request_hash, sha256_prefixed,
};
use crate::core::SessionOrigin;
use crate::store::automations::{
    AdmitManualRunInput, AdmitRunOutcome, AutomationRecord, AutomationRunRecord,
    CallerMachinePlacement, MarkSeenOutcome, StageRevisionInput, StageRevisionResult,
};
use crate::web_push::endpoint_sha256;

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Deserialize)]
pub struct LimitQuery {
    #[serde(default = "default_limit")]
    pub limit: i64,
    #[serde(default = "default_true")]
    pub unread_only: bool,
}

fn default_limit() -> i64 {
    25
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageRequest {
    #[serde(default)]
    pub agent_id: Option<String>,
    pub operation_id: String,
    #[serde(default)]
    pub slug: Option<String>,
    /// Canonical context directory files (`automation.jsonc`, declared prompt file,
    /// and any scripts). `prompt_text` is derived directly from `files[spec.prompt.file]`.
    pub files: BTreeMap<String, String>,
    /// Optional redundant spec; if provided, must match parsed `files["automation.jsonc"]`.
    #[serde(default)]
    pub spec: Option<AutomationSpecV1>,
    /// Optional redundant prompt; if provided, must match `files[spec.prompt.file]` byte-for-byte.
    #[serde(default)]
    pub prompt_text: Option<String>,
    /// Optional enrolled runtime Machine ID (validated server-side).
    #[serde(default)]
    pub runtime_machine_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationRequest {
    pub operation_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushPrefsRequest {
    pub endpoint: String,
    #[serde(default)]
    pub completed: Option<bool>,
    #[serde(default)]
    pub needs_attention: Option<bool>,
    #[serde(default)]
    pub failed: Option<bool>,
    /// Must be explicitly advertised by the active service worker; omitted means
    /// leave stored capability unchanged (never assumes v2).
    #[serde(default)]
    pub advertised_max_payload_version: Option<i64>,
}

pub(super) fn json_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "error": { "code": code, "message": message.into() } })),
    )
        .into_response()
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Query(query): Query<ListQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let policy = ServicePolicy::from_state(&state);
    match store
        .list_automations(&auth_req.principal.user_id, query.include_archived)
        .await
    {
        Ok(automations) => {
            let rows =
                agent_binding::list_rows(store, &auth_req.principal.user_id, automations).await;
            Json(json!({
                "enabled": policy.enabled,
                "colocated_trusted_unattended_enabled": state.allow_colocated_trusted_unattended,
                "automations": rows,
            }))
            .into_response()
        }
        Err(err) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store_error",
            err.to_string(),
        ),
    }
}

pub async fn triage(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Query(query): Query<LimitQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    match store
        .list_automation_triage_runs(&auth_req.principal.user_id, query.unread_only, query.limit)
        .await
    {
        Ok(items) => {
            let unread_count = items.iter().filter(|i| i.run.seen_at_ms.is_none()).count();
            Json(json!({ "items": items, "unread_count": unread_count })).into_response()
        }
        Err(err) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store_error",
            err.to_string(),
        ),
    }
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let Ok(Some(auto)) = store
        .get_automation(&auth_req.principal.user_id, &id_or_slug)
        .await
    else {
        return json_error(StatusCode::NOT_FOUND, "not_found", "Automation not found");
    };
    let active_revision = match auto.active_revision_id.as_deref() {
        Some(id) => store.get_automation_revision(id).await.ok().flatten(),
        None => None,
    };
    let pending_revision = match auto.pending_revision_id.as_deref() {
        Some(id) => store.get_automation_revision(id).await.ok().flatten(),
        None => None,
    };
    let runs = store
        .list_automation_runs(&auto.id, 20)
        .await
        .unwrap_or_default();
    let colocated = pending_revision
        .as_ref()
        .or(active_revision.as_ref())
        .is_some_and(|r| {
            r.execution_profile == ExecutionProfile::TrustedUnattended.as_str()
                && is_colocated_placement(&state, &r.execution_machine_id, &r.runtime_machine_id)
        });
    let mut response = json!({
        "automation": auto,
        "active_revision": active_revision,
        "pending_revision": pending_revision,
        "recent_runs": runs,
        "colocated_trusted_unattended_enabled": state.allow_colocated_trusted_unattended,
        "colocated_trusted_unattended": colocated,
        "step_up_fresh": auth::browser_has_recent_step_up(&auth_req, now_ms()),
    });
    for (key, id) in [
        ("active_revision", auto.active_revision_id.as_deref()),
        ("pending_revision", auto.pending_revision_id.as_deref()),
        (
            "automation",
            auto.active_revision_id
                .as_deref()
                .or(auto.pending_revision_id.as_deref()),
        ),
    ] {
        agent_binding::annotate(store, &auth_req.principal.user_id, id, &mut response[key]).await;
    }
    Json(response).into_response()
}

pub async fn stage(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Json(req): Json<StageRequest>,
) -> Response {
    if let Err(code) = auth::require_mutable_principal(&auth_req) {
        return json_error(
            StatusCode::FORBIDDEN,
            code,
            "Viewer role cannot stage automations",
        );
    }
    match stage_inner(
        &state,
        &auth_req.principal.user_id,
        &id_or_slug,
        req,
        None,
        None,
    )
    .await
    {
        Ok(result) => Json(json!({
            "automation_id": result.automation.id,
            "slug": result.automation.slug,
            "revision_id": result.revision.id,
            "revision_seq": result.revision.revision_seq,
            "approval_status": result.revision.approval_status,
            "definition_digest": result.revision.definition_digest,
            "bundle_definition_digest": result.revision.bundle_definition_digest,
            "context_tree_digest": result.revision.context_tree_digest,
            "replayed": result.replayed,
            "automation": result.automation,
            "revision": result.revision,
        }))
        .into_response(),
        Err((status, code, msg)) => json_error(status, code, msg),
    }
}

/// Shared staging logic invoked by both HTTP `POST /api/automations/{id}/stage`
/// and Cowboy MCP `automations.stage` (never auto-approves).
pub async fn stage_inner(
    state: &AppState,
    owner_user_id: &str,
    id_or_slug: &str,
    mut req: StageRequest,
    staged_by_session_id: Option<String>,
    caller_placement: Option<CallerMachinePlacement>,
) -> Result<StageRevisionResult, (StatusCode, &'static str, String)> {
    let Some(store) = state.store.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable".into(),
        ));
    };
    if req.operation_id.is_empty()
        || req.operation_id.len() > 128
        || req.operation_id.contains('\0')
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid_operation_id",
            "operation_id is required".into(),
        ));
    }
    let policy = ServicePolicy::from_state(state);
    let bundle = build_canonical_bundle(std::mem::take(&mut req.files), policy.validation_policy())
        .map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                "invalid_automation_bundle",
                err.to_string(),
            )
        })?;
    check_redundant_fields(&req, &bundle)?;
    let (bundle, binding, runtime) = agent_binding::project(
        state,
        owner_user_id,
        req.agent_id.as_deref(),
        bundle,
        req.runtime_machine_id,
    )
    .await?;
    let input = prepare_stage(
        state,
        owner_user_id,
        id_or_slug,
        PreparedBundle {
            bundle,
            binding: binding.as_ref(),
            runtime,
            operation_id: req.operation_id,
            staged_by_session_id,
            caller_placement,
        },
    )
    .await?;
    match binding {
        Some(b) => {
            store
                .stage_bound_automation(&input, &b.id, b.revision)
                .await
        }
        None => store.stage_automation_revision(&input).await,
    }
    .map_err(map_store_err)
}

struct PreparedBundle<'a> {
    bundle: crate::automations::capture::CapturedContextBundle,
    binding: Option<&'a crate::server::agents::Binding>,
    runtime: Option<String>,
    operation_id: String,
    staged_by_session_id: Option<String>,
    caller_placement: Option<CallerMachinePlacement>,
}

async fn prepare_stage(
    state: &AppState,
    owner_user_id: &str,
    id_or_slug: &str,
    prepared: PreparedBundle<'_>,
) -> Result<StageRevisionInput, (StatusCode, &'static str, String)> {
    let PreparedBundle {
        bundle,
        binding,
        runtime,
        operation_id,
        staged_by_session_id,
        caller_placement,
    } = prepared;
    let policy = ServicePolicy::from_state(state);
    let store = state.store.as_ref().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "store_unavailable",
        "Store unavailable".into(),
    ))?;
    let placement =
        resolve_authoritative_placement(state, owner_user_id, &bundle.spec, runtime.as_deref())
            .await
            .map_err(|(code, msg)| (placement_error_status(code), code, msg))?;

    if binding.is_some()
        && (placement.workspace_id.is_empty() || placement.workspace_canonical_path.is_empty())
    {
        return Err((
            StatusCode::CONFLICT,
            "automation_binding_refused",
            "R2 Agent bindings require an enrolled project workspace".into(),
        ));
    }
    let existing_id = store
        .get_automation(owner_user_id, id_or_slug)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "store_error",
                e.to_string(),
            )
        })?
        .map(|a| a.id);

    let definition_digest = compute_placement_bound_definition_digest(
        &bundle.definition_digest,
        &bundle.context_tree_digest,
        &placement,
    );
    let target_key = existing_id.as_deref().unwrap_or(&bundle.spec.slug);
    let request_hash = compute_stage_request_hash(
        target_key,
        &bundle.definition_digest,
        &bundle.context_tree_digest,
        &placement,
    );
    let request_hash = if let Some(b) = &binding {
        sha256_prefixed(format!("{request_hash}/{}/{}", b.id, b.revision).as_bytes())
    } else {
        request_hash
    };
    let context_files_json = serde_json::to_string(&bundle.files)
        .map_err(|e| (StatusCode::BAD_REQUEST, "invalid_files", e.to_string()))?;
    let pinned_files_json = serde_json::to_string(&bundle.pinned_files)
        .map_err(|e| (StatusCode::BAD_REQUEST, "invalid_pins", e.to_string()))?;

    let input = StageRevisionInput {
        owner_user_id: owner_user_id.to_owned(),
        existing_automation_id: existing_id,
        slug: bundle.spec.slug.clone(),
        title: bundle.spec.title.clone(),
        description: bundle.spec.description.clone(),
        definition_digest,
        bundle_definition_digest: bundle.definition_digest,
        context_tree_digest: bundle.context_tree_digest,
        bundle_bytes: i64::try_from(bundle.bundle_bytes).unwrap_or(i64::MAX),
        canonical_config_json: bundle.canonical_config_json,
        prompt_text: bundle.prompt_text,
        context_files_json,
        pinned_files_json,
        execution_machine_id: placement.execution_machine_id,
        execution_machine_fingerprint: placement.execution_machine_fingerprint,
        runtime_machine_id: placement.runtime_machine_id,
        runtime_machine_fingerprint: placement.runtime_machine_fingerprint,
        workspace_id: placement.workspace_id,
        workspace_canonical_path: placement.workspace_canonical_path,
        pinned_runtime_id: placement.pinned_runtime_id,
        pinned_exec_sha256: placement.pinned_exec_sha256,
        execution_profile: bundle.spec.agent.execution_profile.as_str().to_owned(),
        provider_id: placement.provider_id,
        provider_account_id: placement.provider_account_id,
        staged_by_session_id,
        caller_placement,
        operation_id,
        request_hash,
        max_automations_per_owner: policy.max_automations_per_owner,
        max_pending_revisions_per_automation: policy.max_pending_revisions_per_automation,
        max_owner_bytes: policy.max_revision_storage_bytes_per_owner,
        now_ms: now_ms(),
    };
    Ok(input)
}

pub async fn pause(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Json(req): Json<OperationRequest>,
) -> Response {
    if let Err(code) = auth::require_mutable_principal(&auth_req) {
        return json_error(
            StatusCode::FORBIDDEN,
            code,
            "Viewer role cannot pause automations",
        );
    }
    match pause_inner(
        &state,
        &auth_req.principal.user_id,
        &id_or_slug,
        &req.operation_id,
        None,
    )
    .await
    {
        Ok((auto, replayed)) => Json(json!({
            "automation_id": auto.id,
            "state": auto.state,
            "circuit_open_latched": auto.circuit_open_latched,
            "pause_epoch": auto.pause_epoch,
            "replayed": replayed,
            "automation": auto,
        }))
        .into_response(),
        Err((status, code, msg)) => json_error(status, code, msg),
    }
}

pub async fn pause_inner(
    state: &AppState,
    owner_user_id: &str,
    id_or_slug: &str,
    operation_id: &str,
    caller_placement: Option<&CallerMachinePlacement>,
) -> Result<(AutomationRecord, bool), (StatusCode, &'static str, String)> {
    let Some(store) = state.store.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable".into(),
        ));
    };
    if operation_id.is_empty() || operation_id.len() > 128 {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid_operation_id",
            "operation_id is required".into(),
        ));
    }
    let auto = store
        .get_automation(owner_user_id, id_or_slug)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "store_error",
                e.to_string(),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "not_found",
                "Automation not found".into(),
            )
        })?;
    let request_hash = sha256_prefixed(format!("pause:{}", auto.id).as_bytes());
    let result = store
        .pause_automation(
            owner_user_id,
            &auto.id,
            caller_placement,
            operation_id,
            &request_hash,
            now_ms(),
        )
        .await
        .map_err(map_store_err)?;
    state.automations.notify_stop();
    Ok(result)
}

pub async fn run_now(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Json(req): Json<OperationRequest>,
) -> Response {
    if let Err(code) = auth::require_mutable_principal(&auth_req) {
        return json_error(
            StatusCode::FORBIDDEN,
            code,
            "Viewer role cannot run automations",
        );
    }
    match run_now_inner(
        &state,
        &auth_req.principal.user_id,
        &id_or_slug,
        &req.operation_id,
        None,
    )
    .await
    {
        Ok(val) => Json(val).into_response(),
        Err((status, code, msg)) => json_error(status, code, msg),
    }
}

pub async fn run_now_inner(
    state: &Arc<AppState>,
    owner_user_id: &str,
    id_or_slug: &str,
    operation_id: &str,
    caller_placement: Option<CallerMachinePlacement>,
) -> Result<Value, (StatusCode, &'static str, String)> {
    let policy = ServicePolicy::from_state(state);
    if !policy.enabled {
        return Err((
            StatusCode::CONFLICT,
            "automations_disabled",
            "Automations are disabled in Service configuration".into(),
        ));
    }
    let Some(store) = state.store.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable".into(),
        ));
    };
    if operation_id.is_empty() || operation_id.len() > 128 {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid_operation_id",
            "operation_id is required".into(),
        ));
    }
    let auto = store
        .get_automation(owner_user_id, id_or_slug)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "store_error",
                e.to_string(),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "not_found",
                "Automation not found".into(),
            )
        })?;
    let rev_id = auto.active_revision_id.as_deref().ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            "no_approved_revision",
            "Automation has no approved revision".into(),
        )
    })?;
    let rev = store
        .executable_automation_revision(rev_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "store_error",
                e.to_string(),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "revision_not_found",
                "Active revision not found".into(),
            )
        })?;
    if !state
        .supervisor
        .runtime_allowed(&rev.provider_id, &rev.runtime_machine_id)
    {
        return Err((
            StatusCode::CONFLICT,
            "runtime_refused",
            "Runtime placement refused".into(),
        ));
    }
    let spec: AutomationSpecV1 = serde_json::from_str(&rev.canonical_config_json).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_stored_spec",
            e.to_string(),
        )
    })?;
    if let Err(code) =
        auth::reauthorize_owner(state, owner_user_id, rev.provider_account_id.as_deref()).await
    {
        return Err((
            StatusCode::FORBIDDEN,
            code,
            format!("Owner reauthorization failed ({code})"),
        ));
    }
    let overlap_policy = match spec.trigger.overlap {
        crate::automations::spec::OverlapPolicy::Skip => "skip",
        crate::automations::spec::OverlapPolicy::QueueOne => "queue_one",
        crate::automations::spec::OverlapPolicy::CancelPrevious => "cancel_previous",
    };
    let request_hash = sha256_prefixed(format!("run_now:{}", auto.id).as_bytes());
    let outcome = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            automation_id: auto.id.clone(),
            owner_user_id: owner_user_id.to_owned(),
            operation_id: operation_id.to_owned(),
            request_hash,
            overlap_policy: overlap_policy.to_owned(),
            caller_placement,
            limits: policy.admission_limits(),
            now_ms: now_ms(),
        })
        .await
        .map_err(map_store_err)?;

    format_manual_admit_outcome(state, outcome)
}

fn format_manual_admit_outcome(
    state: &AppState,
    outcome: AdmitRunOutcome,
) -> Result<Value, (StatusCode, &'static str, String)> {
    match outcome {
        AdmitRunOutcome::Admitted {
            run,
            cancelled_previous_run_id,
        } => {
            state.automations.wake();
            Ok(json!({
                "run_id": run.id,
                "state": run.state,
                "cancelled_previous_run_id": cancelled_previous_run_id,
                "run": run,
            }))
        }
        AdmitRunOutcome::QueuedFollowup {
            run,
            stopping_previous_run_id,
        } => {
            if stopping_previous_run_id.is_some() {
                state.automations.notify_stop();
            } else {
                state.automations.wake();
            }
            Ok(json!({
                "run_id": run.id,
                "state": run.state,
                "stopping_previous_run_id": stopping_previous_run_id,
                "run": run,
            }))
        }
        AdmitRunOutcome::DeferredCapacity { run, reason } => {
            state.automations.wake();
            Ok(json!({
                "run_id": run.id,
                "state": run.state,
                "reason": reason,
                "run": run,
            }))
        }
        AdmitRunOutcome::SkippedOverlap { run } => Ok(json!({
            "run_id": run.id,
            "state": run.state,
            "skipped": true,
            "run": run,
        })),
        AdmitRunOutcome::RateLimited { retry_after_ms } => Err((
            StatusCode::TOO_MANY_REQUESTS,
            "manual_run_rate_limited",
            format!("Manual run rate-limited; retry after {retry_after_ms} ms"),
        )),
        AdmitRunOutcome::NotRunnable { reason } => {
            let status = if reason == "cross_machine_denied" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::CONFLICT
            };
            Err((status, "not_runnable", reason))
        }
        AdmitRunOutcome::SlotAlreadyClaimed | AdmitRunOutcome::StaleSnapshot => Err((
            StatusCode::CONFLICT,
            "slot_conflict",
            "Concurrent state change; retry".into(),
        )),
        AdmitRunOutcome::Replayed { response_json } => {
            let val: Value = serde_json::from_str(&response_json).unwrap_or_else(|_| json!({}));
            Ok(json!({ "replayed": true, "result": val }))
        }
    }
}

pub async fn list_runs(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Query(query): Query<LimitQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let Ok(Some(auto)) = store
        .get_automation(&auth_req.principal.user_id, &id_or_slug)
        .await
    else {
        return json_error(StatusCode::NOT_FOUND, "not_found", "Automation not found");
    };
    match store.list_automation_runs(&auto.id, query.limit).await {
        Ok(runs) => Json(json!({ "automation_id": auto.id, "runs": runs })).into_response(),
        Err(err) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store_error",
            err.to_string(),
        ),
    }
}

pub async fn get_run(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path((id_or_slug, run_id)): Path<(String, String)>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let Ok(Some(auto)) = store
        .get_automation(&auth_req.principal.user_id, &id_or_slug)
        .await
    else {
        return json_error(StatusCode::NOT_FOUND, "not_found", "Automation not found");
    };
    let Ok(Some(run)) = store.get_automation_run(&run_id).await else {
        return json_error(StatusCode::NOT_FOUND, "run_not_found", "Run not found");
    };
    if run.automation_id != auto.id {
        return json_error(StatusCode::NOT_FOUND, "run_not_found", "Run not found");
    }
    let revision = store
        .get_automation_revision(&run.revision_id)
        .await
        .ok()
        .flatten();
    let colocated = revision.as_ref().is_some_and(|r| {
        r.execution_profile == ExecutionProfile::TrustedUnattended.as_str()
            && is_colocated_placement(&state, &r.execution_machine_id, &r.runtime_machine_id)
    });
    Json(json!({
        "automation": auto,
        "run": run,
        "revision": revision,
        "colocated_trusted_unattended": colocated,
    }))
    .into_response()
}

pub async fn mark_seen(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path((id_or_slug, run_id)): Path<(String, String)>,
) -> Response {
    match mark_seen_inner(&state, &auth_req.principal.user_id, &id_or_slug, &run_id).await {
        Ok(run) => Json(json!({ "run": run })).into_response(),
        Err((status, code, msg)) => json_error(status, code, msg),
    }
}

pub async fn mark_seen_inner(
    state: &AppState,
    owner_user_id: &str,
    id_or_slug: &str,
    run_id: &str,
) -> Result<AutomationRunRecord, (StatusCode, &'static str, String)> {
    let Some(store) = state.store.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable".into(),
        ));
    };
    let auto = store
        .get_automation(owner_user_id, id_or_slug)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "store_error",
                e.to_string(),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "not_found",
                "Automation not found".into(),
            )
        })?;
    let now = now_ms();
    let outcome = store
        .mark_automation_run_seen(owner_user_id, &auto.id, run_id, now)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "store_error",
                e.to_string(),
            )
        })?;
    match outcome {
        MarkSeenOutcome::NotFound => Err((
            StatusCode::NOT_FOUND,
            "run_not_found",
            "Run not found for this Automation".into(),
        )),
        MarkSeenOutcome::NotTerminal => Err((
            StatusCode::CONFLICT,
            "run_not_terminal",
            "Only completed, needs_attention, or failed runs can be marked seen".into(),
        )),
        MarkSeenOutcome::Marked | MarkSeenOutcome::AlreadySeen => {
            let run = store
                .get_automation_run(run_id)
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "store_error",
                        e.to_string(),
                    )
                })?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        "run_not_found",
                        "Run not found".into(),
                    )
                })?;
            if outcome == MarkSeenOutcome::Marked {
                broadcast_run_seen(
                    state,
                    owner_user_id,
                    &auto.id,
                    &run.id,
                    run.seen_at_ms.unwrap_or(now),
                );
            }
            Ok(run)
        }
    }
}

/// Interactive `Continue in Session` handoff (`docs/automations.md` §6):
/// creates a fresh ordinary interactive session owned by the user (without an
/// `automation_run` fence) seeded with the run's outcome summary as a Draft so
/// the user can inspect, edit, and continue work safely.
pub async fn continue_run(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path((id_or_slug, run_id)): Path<(String, String)>,
) -> Response {
    if let Err((status, code)) = auth::require_interactive_browser(&auth_req) {
        return json_error(status, code, "Interactive browser session required");
    }
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let Ok(Some(auto)) = store
        .get_automation(&auth_req.principal.user_id, &id_or_slug)
        .await
    else {
        return json_error(StatusCode::NOT_FOUND, "not_found", "Automation not found");
    };
    let Ok(Some(run)) = store.get_automation_run(&run_id).await else {
        return json_error(StatusCode::NOT_FOUND, "run_not_found", "Run not found");
    };
    if run.automation_id != auto.id {
        return json_error(StatusCode::NOT_FOUND, "run_not_found", "Run not found");
    }
    let Ok(Some(rev)) = store.executable_automation_revision(&run.revision_id).await else {
        return json_error(
            StatusCode::NOT_FOUND,
            "revision_not_found",
            "Revision not found",
        );
    };
    if !state
        .supervisor
        .runtime_allowed(&rev.provider_id, &rev.runtime_machine_id)
    {
        return json_error(
            StatusCode::CONFLICT,
            "runtime_refused",
            "Runtime placement refused",
        );
    }
    let session_id = state.supervisor.reserve_session_id();
    let account_id = rev
        .provider_account_id
        .as_deref()
        .and_then(|s| crate::provider_account::ProviderAccountId::try_from(s.to_owned()).ok());
    let runtime_machine_id = (rev.runtime_machine_id != rev.execution_machine_id)
        .then(|| rev.runtime_machine_id.clone());
    let cwd =
        (!rev.workspace_canonical_path.is_empty()).then(|| rev.workspace_canonical_path.clone());
    let new_req = super::super::NewSessionRequest {
        agent_id: None,
        agent_revision: None,
        overrides: serde_json::Value::Null,
        binding: None,
        context_sources: Vec::new(),
        reserved_id: Some(session_id.clone()),
        retained_auth_generation: None,
        provider: rev.provider_id.clone(),
        provider_account_id: account_id,
        folder_id: None,
        preset: None,
        sol_delegation: None,
        defer_sol_delegation_snapshot: false,
        runtime_machine_id,
        machine_id: rev.execution_machine_id.clone(),
        cwd,
        origin: SessionOrigin::Web,
        system: false,
        initial_prompt: None,
    };
    let caller = auth_req.caller.clone();
    let create_res = super::super::session_api::api_new_session(
        State(Arc::clone(&state)),
        Extension(auth_req),
        Json(new_req),
    )
    .await;
    if !create_res.status().is_success() {
        let status = create_res.status();
        let detail = axum::body::to_bytes(create_res.into_body(), 16 * 1024)
            .await
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|_| "Failed to create continuation session".to_owned());
        return json_error(status, "continue_session_failed", detail);
    }
    state
        .hub
        .rename_session(&session_id, format!("Continue: {}", auto.title));
    let seed_text = format!(
        "Continuing from Automation `{}` (run `{}` · state: `{}`)\n\nHeadline: {}\n\n{}",
        auto.slug,
        run.id,
        run.state.as_str(),
        run.headline.as_deref().unwrap_or("(none)"),
        run.summary_md.as_deref().unwrap_or("")
    );
    state
        .hub
        .add_draft(&session_id, seed_text, Vec::new(), None, &caller);
    Json(json!({
        "session_id": session_id,
        "url": format!("/?session={session_id}"),
        "automation_id": auto.id,
        "run_id": run.id,
    }))
    .into_response()
}

pub async fn update_push_prefs(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Json(req): Json<PushPrefsRequest>,
) -> Response {
    if let Err((status, code)) = auth::require_interactive_browser(&auth_req) {
        return json_error(
            status,
            code,
            "Web Push preferences must be updated from an authenticated browser session",
        );
    }
    let Some(store) = state.store.as_ref() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    if let Some(v) = req.advertised_max_payload_version
        && !(1..=2).contains(&v)
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "unsupported_push_payload_version",
            "advertised_max_payload_version must be 1 or 2",
        );
    }
    let key = endpoint_sha256(&req.endpoint);
    let now = now_ms();
    match store
        .upsert_automation_push_settings(
            &key,
            &auth_req.principal.user_id,
            req.advertised_max_payload_version,
            req.completed,
            req.needs_attention,
            req.failed,
            now,
        )
        .await
    {
        Ok(generation) => Json(json!({
            "updated": true,
            "subscription_generation": generation,
            "advertised_max_payload_version": req.advertised_max_payload_version,
        }))
        .into_response(),
        Err(err) => {
            let (status, code, msg) = map_store_err(err);
            json_error(status, code, msg)
        }
    }
}

pub(super) fn placement_error_status(code: &str) -> StatusCode {
    match code {
        "colocated_trusted_unattended_refused" => StatusCode::FORBIDDEN,
        "store_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "machine_not_enrolled" | "machine_revoked" | "workspace_not_enrolled" => {
            StatusCode::CONFLICT
        }
        _ => StatusCode::BAD_REQUEST,
    }
}

pub(super) fn map_store_err(err: anyhow::Error) -> (StatusCode, &'static str, String) {
    let text = err.to_string();
    if text.contains("automation_binding_refused")
        || text.contains("agent_conflict")
        || text.contains("unsupported binding constraint")
        || text.contains("unenforceable automation binding")
    {
        (
            StatusCode::CONFLICT,
            "automation_binding_refused",
            "The Agent binding cannot be enforced for this automation".into(),
        )
    } else if text.contains("cross_machine_denied") {
        (StatusCode::FORBIDDEN, "cross_machine_denied", text)
    } else if text.contains("browser_approval_required") {
        (StatusCode::FORBIDDEN, "browser_approval_required", text)
    } else if text.contains("operation_id_conflict") {
        (StatusCode::CONFLICT, "operation_id_conflict", text)
    } else if text.contains("quota_exceeded") {
        (StatusCode::CONFLICT, "quota_exceeded", text)
    } else if text.contains("challenge_")
        || text.contains("revision_digest_changed")
        || text.contains("pending_revision_changed")
        || text.contains("automation_state_changed")
    {
        (StatusCode::CONFLICT, "approval_challenge_rejected", text)
    } else if text.contains("not_found") {
        (StatusCode::NOT_FOUND, "not_found", text)
    } else if text.contains("archived")
        || text.contains("not_pending")
        || text.contains("circuit_not_open")
        || text.contains("automation_not_resumable")
        || text.contains("no_active_revision")
    {
        (StatusCode::CONFLICT, "invalid_state", text)
    } else if text.contains("invalid_payload") || text.contains("missing_expected_") {
        (StatusCode::BAD_REQUEST, "invalid_request", text)
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, "store_error", text)
    }
}

fn check_redundant_fields(
    req: &StageRequest,
    bundle: &crate::automations::capture::CapturedContextBundle,
) -> Result<(), (StatusCode, &'static str, String)> {
    if let Some(ref supplied_prompt) = req.prompt_text
        && supplied_prompt != &bundle.prompt_text
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "prompt_mismatch",
            "Supplied prompt_text does not match the declared prompt file in bundle".into(),
        ));
    }
    if let Some(ref supplied_spec) = req.spec
        && supplied_spec != &bundle.spec
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "spec_mismatch",
            "Supplied spec does not match files[\"automation.jsonc\"]".into(),
        ));
    }
    if let Some(ref slug) = req.slug
        && slug != &bundle.spec.slug
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "slug_mismatch",
            "Request slug must match automation.jsonc slug".into(),
        ));
    }

    Ok(())
}
