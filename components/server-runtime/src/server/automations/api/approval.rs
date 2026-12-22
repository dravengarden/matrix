//! Human-in-the-loop approval intent & freshly stepped-up browser confirmation
//! ceremony (`docs/automations.md` §4.1).
//!
//! Security boundary:
//! - `POST /api/automations/{id}/intents`: callable by CLI Bearer or browser;
//!   creates an opaque secret-free intent record (`ChallengeKind::Intent`) and
//!   returns `/?automation=<id>&approval_intent=<intent_id>`.
//! - `GET /api/automations/{id}/intents/{intent_id}`: interactive browser cookie
//!   ONLY; returns full pending revision bundle, colocation disclosure, and
//!   whether the browser session currently has recent step-up.
//! - `POST /api/automations/{id}/challenges`: strictly requires an interactive
//!   browser cookie session WITH recent step-up (`428 step_up_required` if stale);
//!   mints a single-use 256-bit confirmation proof bound to `browser_session_id`.
//! - `POST /api/automations/{id}/{approve|reject|resume|archive}`: strictly
//!   requires the same stepped-up browser cookie session and verifies the full
//!   action tuple atomically inside SQL.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::super::super::{AppState, AuthenticatedProductRequest};
use super::super::{
    ServicePolicy, auth, check_trusted_unattended_placement, is_colocated_placement, now_ms,
};
use super::{json_error, map_store_err};
use crate::automations::schedule::compute_next_slot;
use crate::automations::spec::{AutomationSpecV1, ExecutionProfile};
use crate::store::automations::{
    AutomationState, ChallengeAction, ChallengeKind, ConsumeChallengeInput, CreateChallengeInput,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentRequest {
    pub action: String,
    #[serde(default)]
    pub revision_id: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeRequest {
    pub action: String,
    #[serde(default)]
    pub revision_id: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsumeChallengeRequest {
    pub challenge_id: String,
    pub token: String,
    pub operation_id: String,
    pub expected_pause_epoch: i64,
    #[serde(default)]
    pub revision_id: Option<String>,
    #[serde(default)]
    pub definition_digest: Option<String>,
    #[serde(default)]
    pub context_tree_digest: Option<String>,
}

/// Create a secret-free approval intent (`ChallengeKind::Intent`). Callable by
/// CLI Bearer credentials or browser operators; never mints a confirmation secret.
pub async fn create_intent(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Json(req): Json<IntentRequest>,
) -> Response {
    if let Err(code) = auth::require_mutable_principal(&auth_req) {
        return json_error(
            StatusCode::FORBIDDEN,
            code,
            "Viewer role cannot create approval intents",
        );
    }
    let Some(store) = state.automations.ledger() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let Ok(action) = ChallengeAction::parse(&req.action) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_action",
            "action must be approve, reject, resume_circuit, or archive",
        );
    };
    let Ok(Some(auto)) = store
        .get_automation(&auth_req.principal.user_id, &id_or_slug)
        .await
    else {
        return json_error(StatusCode::NOT_FOUND, "not_found", "Automation not found");
    };
    if auto.state == AutomationState::Archived {
        return json_error(
            StatusCode::CONFLICT,
            "automation_archived",
            "Archived Automations cannot be modified",
        );
    }
    let (revision_id, expected_def, expected_tree) =
        match resolve_action_revision(&state, store, &auto, action, req.revision_id.as_deref())
            .await
        {
            Ok(tuple) => tuple,
            Err(resp) => return resp,
        };
    let op_id = req
        .operation_id
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .unwrap_or_else(|| cowboy::model::short_id::mint_l("op"));
    let now = now_ms();
    let expires_at_ms = now.saturating_add(auth::CHALLENGE_TTL_MS);
    match store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: auto.id.clone(),
            owner_user_id: auth_req.principal.user_id.clone(),
            kind: ChallengeKind::Intent,
            action,
            revision_id,
            expected_definition_digest: expected_def,
            expected_context_tree_digest: expected_tree,
            expected_pause_epoch: auto.pause_epoch,
            expected_state: auto.state.as_str().to_owned(),
            operation_id: op_id.clone(),
            browser_session_id: None,
            token_sha256: format!("intent:{}", Uuid::new_v4().simple()),
            expires_at_ms,
            now_ms: now,
        })
        .await
    {
        Ok(intent) => {
            let approval_url = auth::build_intent_url(
                state.public_origins.as_ref(),
                &auto.id,
                &intent.challenge_id,
            );
            Json(json!({
                "intent_id": intent.challenge_id,
                "automation_id": auto.id,
                "action": action,
                "revision_id": intent.revision_id,
                "expected_definition_digest": intent.expected_definition_digest,
                "expected_context_tree_digest": intent.expected_context_tree_digest,
                "expected_pause_epoch": intent.expected_pause_epoch,
                "operation_id": op_id,
                "approval_url": approval_url,
                "expires_at_ms": expires_at_ms,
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

/// Inspect an approval intent from an authenticated interactive browser session
/// (cookie-only) so the UI can display full revision contents, colocation
/// disclosure, and current step-up freshness before minting confirmation proof.
pub async fn get_intent(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path((id_or_slug, intent_id)): Path<(String, String)>,
) -> Response {
    if let Err((status, code)) = auth::require_interactive_browser(&auth_req) {
        return json_error(
            status,
            code,
            "Interactive browser session required to inspect approval intent",
        );
    }
    let Some(store) = state.automations.ledger() else {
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
    let Ok(Some(intent)) = store.get_automation_approval_challenge(&intent_id).await else {
        return json_error(
            StatusCode::NOT_FOUND,
            "intent_not_found",
            "Intent not found",
        );
    };
    if intent.owner_user_id != auth_req.principal.user_id
        || intent.automation_id != auto.id
        || intent.kind != ChallengeKind::Intent
    {
        return json_error(
            StatusCode::NOT_FOUND,
            "intent_not_found",
            "Intent not found",
        );
    }
    let now = now_ms();
    if intent.state != "pending" || intent.expires_at_ms <= now {
        return json_error(
            StatusCode::GONE,
            "intent_expired",
            "Approval intent has expired or was already consumed",
        );
    }
    let target_revision = match intent
        .revision_id
        .as_deref()
        .or(auto.active_revision_id.as_deref())
    {
        Some(rev_id) => store.get_automation_revision(rev_id).await.ok().flatten(),
        None => None,
    };
    let active_revision = match auto.active_revision_id.as_deref() {
        Some(rev_id) => store.get_automation_revision(rev_id).await.ok().flatten(),
        None => None,
    };
    let colocated_trusted_unattended = target_revision.as_ref().is_some_and(|r| {
        r.execution_profile == ExecutionProfile::TrustedUnattended.as_str()
            && is_colocated_placement(&state, &r.execution_machine_id, &r.runtime_machine_id)
    });
    Json(json!({
        "intent": intent,
        "automation": auto,
        "revision": target_revision,
        "active_revision": active_revision,
        "colocated_trusted_unattended": colocated_trusted_unattended,
        "colocated_trusted_unattended_enabled": state.allow_colocated_trusted_unattended,
        "step_up_fresh": auth::browser_has_recent_step_up(&auth_req, now),
    }))
    .into_response()
}

/// Mint a single-use confirmation proof (`ChallengeKind::Challenge`).
/// Strictly requires an interactive browser cookie session WITH recent step-up
/// (`428 Precondition Required` if stale; `403` for Bearer/CLI tokens).
pub async fn create_challenge(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Json(req): Json<ChallengeRequest>,
) -> Response {
    let now = now_ms();
    let browser_session_id = match auth::require_stepped_up_browser(&auth_req, now) {
        Ok(sid) => sid.to_owned(),
        Err((status, code)) => {
            return json_error(
                status,
                code,
                if status == StatusCode::PRECONDITION_REQUIRED {
                    "Recent login or Passkey step-up verification is required before confirming this Automation action"
                } else {
                    "Freshly authenticated interactive browser session is required to mint confirmation proof"
                },
            );
        }
    };
    let Some(store) = state.automations.ledger() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Store unavailable",
        );
    };
    let Ok(action) = ChallengeAction::parse(&req.action) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_action",
            "action must be approve, reject, resume_circuit, or archive",
        );
    };
    let Ok(Some(auto)) = store
        .get_automation(&auth_req.principal.user_id, &id_or_slug)
        .await
    else {
        return json_error(StatusCode::NOT_FOUND, "not_found", "Automation not found");
    };
    if auto.state == AutomationState::Archived {
        return json_error(
            StatusCode::CONFLICT,
            "automation_archived",
            "Archived Automations cannot be modified",
        );
    }
    let (revision_id, expected_def, expected_tree) =
        match resolve_action_revision(&state, store, &auto, action, req.revision_id.as_deref())
            .await
        {
            Ok(tuple) => tuple,
            Err(resp) => return resp,
        };
    let Ok((token, token_sha256)) = auth::mint_challenge_token() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "rng_error",
            "Failed to mint challenge token",
        );
    };
    let op_id = req
        .operation_id
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .unwrap_or_else(|| cowboy::model::short_id::mint_l("op"));
    let expires_at_ms = now.saturating_add(auth::CHALLENGE_TTL_MS);
    match store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: auto.id.clone(),
            owner_user_id: auth_req.principal.user_id.clone(),
            kind: ChallengeKind::Challenge,
            action,
            revision_id,
            expected_definition_digest: expected_def,
            expected_context_tree_digest: expected_tree,
            expected_pause_epoch: auto.pause_epoch,
            expected_state: auto.state.as_str().to_owned(),
            operation_id: op_id.clone(),
            browser_session_id: Some(browser_session_id),
            token_sha256,
            expires_at_ms,
            now_ms: now,
        })
        .await
    {
        Ok(challenge) => Json(json!({
            "challenge_id": challenge.challenge_id,
            "automation_id": auto.id,
            "action": action,
            "revision_id": challenge.revision_id,
            "expected_definition_digest": challenge.expected_definition_digest,
            "expected_context_tree_digest": challenge.expected_context_tree_digest,
            "expected_pause_epoch": challenge.expected_pause_epoch,
            "operation_id": op_id,
            "token": token,
            "expires_at_ms": expires_at_ms,
        }))
        .into_response(),
        Err(err) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store_error",
            err.to_string(),
        ),
    }
}

pub async fn approve(
    state: State<Arc<AppState>>,
    auth_req: Extension<AuthenticatedProductRequest>,
    path: Path<String>,
    body: Json<ConsumeChallengeRequest>,
) -> Response {
    consume_browser_action(state, auth_req, path, body, ChallengeAction::Approve).await
}

pub async fn reject(
    state: State<Arc<AppState>>,
    auth_req: Extension<AuthenticatedProductRequest>,
    path: Path<String>,
    body: Json<ConsumeChallengeRequest>,
) -> Response {
    consume_browser_action(state, auth_req, path, body, ChallengeAction::Reject).await
}

pub async fn resume(
    state: State<Arc<AppState>>,
    auth_req: Extension<AuthenticatedProductRequest>,
    path: Path<String>,
    body: Json<ConsumeChallengeRequest>,
) -> Response {
    consume_browser_action(state, auth_req, path, body, ChallengeAction::ResumeCircuit).await
}

pub async fn archive(
    state: State<Arc<AppState>>,
    auth_req: Extension<AuthenticatedProductRequest>,
    path: Path<String>,
    body: Json<ConsumeChallengeRequest>,
) -> Response {
    consume_browser_action(state, auth_req, path, body, ChallengeAction::Archive).await
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
async fn resolve_action_revision(
    state: &AppState,
    store: &crate::server::automations::ledger::Ledger,
    auto: &crate::store::automations::AutomationRecord,
    action: ChallengeAction,
    requested_revision_id: Option<&str>,
) -> Result<(Option<String>, Option<String>, Option<String>), Response> {
    if matches!(
        action,
        ChallengeAction::Approve | ChallengeAction::ResumeCircuit
    ) {
        let selected = if action == ChallengeAction::Approve {
            requested_revision_id.or(auto.pending_revision_id.as_deref())
        } else {
            auto.active_revision_id.as_deref()
        };
        if let Some(id) = selected {
            let revision = match store.executable_automation_revision(id).await {
                Ok(Some(r))
                    if r.automation_id == auto.id
                        && r.owner_user_id == auto.owner_user_id
                        && state
                            .supervisor
                            .runtime_allowed(&r.provider_id, &r.runtime_machine_id) =>
                {
                    r
                }
                Err(e) if !crate::store::automations::binding_refused(&e) => {
                    return Err(json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "store_error",
                        e.to_string(),
                    ));
                }
                _ => {
                    return Err(json_error(
                        StatusCode::CONFLICT,
                        "automation_binding_refused",
                        "Revision binding or runtime placement refused",
                    ));
                }
            };
            if action == ChallengeAction::Approve || revision.definition_digest.starts_with("v2:") {
                return Ok((
                    Some(revision.id),
                    Some(revision.definition_digest),
                    Some(revision.context_tree_digest),
                ));
            }
        }
    }
    match action {
        ChallengeAction::Approve | ChallengeAction::Reject => {
            let Some(rev_id) = requested_revision_id.or(auto.pending_revision_id.as_deref()) else {
                return Err(json_error(
                    StatusCode::BAD_REQUEST,
                    "no_pending_revision",
                    "No pending revision to approve or reject",
                ));
            };
            let Ok(Some(rev)) = store.get_automation_revision(rev_id).await else {
                return Err(json_error(
                    StatusCode::NOT_FOUND,
                    "revision_not_found",
                    "Revision not found",
                ));
            };
            if rev.automation_id != auto.id {
                return Err(json_error(
                    StatusCode::BAD_REQUEST,
                    "revision_mismatch",
                    "Revision does not belong to automation",
                ));
            }
            Ok((
                Some(rev.id),
                Some(rev.definition_digest),
                Some(rev.context_tree_digest),
            ))
        }
        ChallengeAction::ResumeCircuit | ChallengeAction::Archive => Ok((None, None, None)),
    }
}

async fn consume_browser_action(
    State(state): State<Arc<AppState>>,
    Extension(auth_req): Extension<AuthenticatedProductRequest>,
    Path(id_or_slug): Path<String>,
    Json(req): Json<ConsumeChallengeRequest>,
    action: ChallengeAction,
) -> Response {
    let now = now_ms();
    let browser_session_id = match auth::require_stepped_up_browser(&auth_req, now) {
        Ok(sid) => sid.to_owned(),
        Err((status, code)) => {
            return json_error(
                status,
                code,
                if status == StatusCode::PRECONDITION_REQUIRED {
                    "Recent login or Passkey verification required to complete this Automation action"
                } else {
                    "Interactive browser session is required to approve, reject, resume, or archive an Automation"
                },
            );
        }
    };
    if req.operation_id.is_empty() || req.operation_id.len() > 128 {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_operation_id",
            "operation_id is required",
        );
    }
    let Some(store) = state.automations.ledger() else {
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
    if auto.state == AutomationState::Archived {
        return json_error(
            StatusCode::CONFLICT,
            "automation_archived",
            "Archived Automations cannot be reactivated or modified",
        );
    }
    if let Err(response) =
        resolve_action_revision(&state, store, &auto, action, req.revision_id.as_deref()).await
    {
        return response;
    }
    let policy = ServicePolicy::from_state(&state);
    let (next_slot_at_ms, next_due_at_ms) = match compute_next_schedule_for_action(
        &state,
        store,
        &auto,
        action,
        req.revision_id.as_deref(),
        policy,
        now,
    )
    .await
    {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    let token_sha256 = auth::hash_token(&req.token);
    match store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: req.challenge_id,
            automation_id: auto.id.clone(),
            owner_user_id: auth_req.principal.user_id,
            action,
            token_sha256,
            browser_session_id,
            operation_id: req.operation_id,
            expected_revision_id: req.revision_id,
            expected_definition_digest: req.definition_digest,
            expected_context_tree_digest: req.context_tree_digest,
            expected_pause_epoch: req.expected_pause_epoch,
            next_slot_at_ms,
            next_due_at_ms,
            now_ms: now,
        })
        .await
    {
        Ok(updated) => {
            if action == ChallengeAction::Archive {
                state.automations.notify_stop();
            } else {
                state.automations.wake();
            }
            Json(json!({
                "automation_id": updated.id,
                "state": updated.state,
                "active_revision_id": updated.active_revision_id,
                "pending_revision_id": updated.pending_revision_id,
                "pause_epoch": updated.pause_epoch,
                "next_slot_at_ms": updated.next_slot_at_ms,
                "next_due_at_ms": updated.next_due_at_ms,
                "automation": updated,
            }))
            .into_response()
        }
        Err(err) => {
            let (status, code, msg) = map_store_err(err);
            json_error(status, code, msg)
        }
    }
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
async fn compute_next_schedule_for_action(
    state: &AppState,
    store: &crate::server::automations::ledger::Ledger,
    auto: &crate::store::automations::AutomationRecord,
    action: ChallengeAction,
    requested_rev_id: Option<&str>,
    policy: ServicePolicy,
    now: i64,
) -> Result<(Option<i64>, Option<i64>), Response> {
    if !matches!(
        action,
        ChallengeAction::Approve | ChallengeAction::ResumeCircuit
    ) {
        return Ok((None, None));
    }
    let rev_id = match action {
        ChallengeAction::Approve => requested_rev_id.or(auto.pending_revision_id.as_deref()),
        ChallengeAction::ResumeCircuit => auto.active_revision_id.as_deref(),
        _ => None,
    };
    let Some(rev_id) = rev_id else {
        return Ok((None, None));
    };
    let Ok(Some(rev)) = store.executable_automation_revision(rev_id).await else {
        return Err(json_error(
            StatusCode::NOT_FOUND,
            "revision_not_found",
            "Revision not found",
        ));
    };
    let Ok(spec) = serde_json::from_str::<AutomationSpecV1>(&rev.canonical_config_json) else {
        return Err(json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_stored_spec",
            "Stored revision config could not be decoded",
        ));
    };
    // Re-verify Phase 1A closed matrix, live Machine fingerprints, and colocation gate at approval!
    let diags = spec.validate(policy.validation_policy());
    if !diags.is_empty() {
        return Err(json_error(
            StatusCode::CONFLICT,
            "revision_policy_invalid",
            diags
                .iter()
                .map(|d| format!("{}: {}", d.key, d.message))
                .collect::<Vec<_>>()
                .join("; "),
        ));
    }
    if rev.provider_id == "antigravity" || rev.provider_id == "auto" {
        return Err(json_error(
            StatusCode::CONFLICT,
            "provider_not_eligible_for_automation",
            "Approved revision must resolve to a concrete eligible provider (codex or claude-code)",
        ));
    }
    if let Err((code, detail)) = super::super::validate_phase_1a_placement(
        &rev.execution_machine_id,
        &rev.runtime_machine_id,
    ) {
        return Err(json_error(StatusCode::CONFLICT, code, detail));
    }
    if rev.execution_machine_fingerprint.is_empty()
        || rev.runtime_machine_fingerprint.is_empty()
        || auth::machine_fingerprint(state, &rev.execution_machine_id)
            .await
            .ok()
            .as_deref()
            != Some(rev.execution_machine_fingerprint.as_str())
        || auth::machine_fingerprint(state, &rev.runtime_machine_id)
            .await
            .ok()
            .as_deref()
            != Some(rev.runtime_machine_fingerprint.as_str())
    {
        return Err(json_error(
            StatusCode::CONFLICT,
            "machine_fingerprint_changed",
            "Target Machine enrollment fingerprint changed since staging; re-stage before approving",
        ));
    }
    if spec.agent.execution_profile == ExecutionProfile::TrustedUnattended
        && let Err(code) = check_trusted_unattended_placement(
            state,
            &rev.execution_machine_id,
            &rev.runtime_machine_id,
        )
    {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            code,
            "Colocated trusted_unattended execution requires explicit host flag --allow-colocated-trusted-unattended",
        ));
    }
    let anchor = auto.schedule_anchor_ms.unwrap_or(now);
    let next = compute_next_slot(&auto.id, &spec.trigger, anchor, None, now)
        .ok()
        .flatten();
    Ok((next.map(|s| s.nominal_slot_ms), next.map(|s| s.due_at_ms)))
}
