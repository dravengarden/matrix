//! Owner-authenticated HTTP API, policy-floor helpers, HMAC-bound pagination
//! cursors, lineage resolution, and background guardrail watcher for Cowboy
//! session-level A/B experimentation.
//!
//! Every read and write handler enforces `auth.principal.user_id` ownership,
//! emits `Cache-Control: no-store`, and maps domain rejections to structured
//! `{ "error": { "code": "...", "message": "..." } }` payloads.

use super::*;
use crate::admin::AdminRole;
use crate::store::experiments::{
    AssignmentSource, CommitProposalInput, CreateProposalInput, DebugPinRequest,
    ExperimentActorKind, ExperimentDecisionSnapshotRecord, ExperimentLayer, ExperimentPolicyFloors,
    ExperimentSpec, ExperimentState, ProposalAction, ProposalState, salted_owner_hash,
};
use matrix_server_auth::server::{AuthenticatedProductRequest, session_is_visible};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};

const DEFAULT_LIST_LIMIT: usize = 50;
const MAX_LIST_LIMIT: usize = 100;
const DEFAULT_ASSIGNMENTS_LIMIT: usize = 50;
const MAX_ASSIGNMENTS_LIMIT: usize = 200;
const GUARDRAIL_TICK_SECS: u64 = 60;
const RETENTION_TICKS: u64 = 60;
const MAX_LINEAGE_DEPTH: usize = 64;

fn no_store_json<T: Serialize>(payload: T) -> Response {
    let mut response = Json(payload).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn error_json(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let mut response = (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": message.into(),
            }
        })),
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn map_store_error(error: &anyhow::Error) -> Response {
    let msg = error.to_string();
    let (status, code) = if error.is::<crate::store::LedgerUnavailable>() {
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    } else if msg.contains("not_found") || msg.contains("proposal_not_found") {
        (StatusCode::NOT_FOUND, "not_found")
    } else if msg.contains("revision_conflict") {
        (StatusCode::CONFLICT, "revision_conflict")
    } else if msg.contains("spec_digest_mismatch") {
        (StatusCode::CONFLICT, "spec_digest_mismatch")
    } else if msg.contains("operation_id_conflict") {
        (StatusCode::CONFLICT, "operation_id_conflict")
    } else if msg.contains("layer_already_has_running_experiment") {
        (StatusCode::CONFLICT, "layer_already_has_running_experiment")
    } else if msg.contains("max_active_experiments_reached") {
        (StatusCode::CONFLICT, "max_active_experiments_reached")
    } else if msg.contains("experiment_safety_fenced") {
        (StatusCode::CONFLICT, "experiment_safety_fenced")
    } else if msg.contains("experiment_not_safety_fenced") {
        (StatusCode::CONFLICT, "experiment_not_safety_fenced")
    } else if msg.contains("experiments_disabled") {
        (StatusCode::CONFLICT, "experiments_disabled")
    } else if msg.contains("proposal_not_pending") || msg.contains("invalid_state_transition") {
        (StatusCode::CONFLICT, "invalid_state_transition")
    } else if msg.contains("only_draft_editable") || msg.contains("already exists") {
        (StatusCode::CONFLICT, "conflict")
    } else if msg.contains("invalid")
        || msg.contains("must ")
        || msg.contains("unsupported")
        || msg.contains("duplicate")
        || msg.contains("floor")
        || msg.contains("fixed_allocation_only")
    {
        (StatusCode::BAD_REQUEST, "invalid_experiment_spec")
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, "storage_error")
    };
    error_json(status, code, msg)
}

fn principal_json(auth: &AuthenticatedProductRequest) -> String {
    json!({
        "user_id": auth.principal.user_id,
        "username": auth.principal.username,
        "role": format!("{:?}", auth.principal.role).to_lowercase(),
    })
    .to_string()
}

/// Read operator-owned hard policy floors from live Service configuration.
#[must_use]
pub fn policy_floors_from_config(cfg: &crate::config::Handle) -> ExperimentPolicyFloors {
    let enabled = cfg.get(&crate::config::schema::EXPERIMENTS_ENABLED);
    let max_active = usize::try_from(
        cfg.get(&crate::config::schema::EXPERIMENTS_MAX_ACTIVE)
            .clamp(1, 64),
    )
    .unwrap_or(8);
    let hard_min_sessions = u32::try_from(
        cfg.get(&crate::config::schema::EXPERIMENTS_HARD_MIN_SESSIONS_PER_ARM)
            .clamp(1, 100_000),
    )
    .unwrap_or(20);
    let hard_min_days = u32::try_from(
        cfg.get(&crate::config::schema::EXPERIMENTS_HARD_MIN_DAYS)
            .clamp(1, 365),
    )
    .unwrap_or(3);
    let hard_srm_alpha = cfg
        .get(&crate::config::schema::EXPERIMENTS_HARD_SRM_ALPHA)
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0 && *v < 0.5)
        .unwrap_or(0.001);
    ExperimentPolicyFloors {
        enabled,
        max_active_experiments: max_active,
        hard_min_sessions_per_arm: hard_min_sessions,
        hard_min_days,
        hard_srm_alpha,
    }
}

/// Collect `session_id` and every transitive ancestor across durable `auth_parent`,
/// `forked_from`, `continued_from`, `subagent_parent_id`, and `swarm_coordinator_id`.
/// Fails closed with `Err("lineage_unknown")` when an intermediate parent is unknown
/// or the ancestry graph exceeds `MAX_LINEAGE_DEPTH`.
pub fn resolve_lineage_session_ids(
    hub: &Hub,
    session_id: &str,
) -> Result<Vec<String>, &'static str> {
    let mut visited = HashSet::with_capacity(8);
    let mut ordered = Vec::with_capacity(8);
    let mut queue = VecDeque::new();
    visited.insert(session_id.to_owned());
    ordered.push(session_id.to_owned());
    queue.push_back(session_id.to_owned());

    while let Some(current) = queue.pop_front() {
        if ordered.len() > MAX_LINEAGE_DEPTH {
            return Err("lineage_unknown");
        }
        match hub.auth_parent_status(&current) {
            crate::core::AuthParentStatus::KnownRoot => {}
            crate::core::AuthParentStatus::Unknown => return Err("lineage_unknown"),
            crate::core::AuthParentStatus::Parent {
                parent_id,
                parent_is_root,
            } => {
                if visited.insert(parent_id.clone()) {
                    ordered.push(parent_id.clone());
                    if !parent_is_root {
                        queue.push_back(parent_id);
                    }
                }
            }
        }
        if let Some(info) = hub.session_info(&current) {
            for edge in [
                info.meta.forked_from.as_deref(),
                info.meta.continued_from.as_deref(),
                info.meta.subagent_parent_id.as_deref(),
                info.meta.swarm_coordinator_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                if visited.insert(edge.to_owned()) {
                    ordered.push(edge.to_owned());
                    queue.push_back(edge.to_owned());
                }
            }
        }
    }
    Ok(ordered)
}

fn cursor_mac(service_id: &str, owner: &str, scope: &str, offset: usize) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"cowboy-experiments-cursor-v1:");
    hasher.update(service_id.as_bytes());
    hasher.update(b":");
    hasher.update(owner.as_bytes());
    hasher.update(b":");
    hasher.update(scope.as_bytes());
    hasher.update(b":");
    hasher.update(offset.to_string().as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for byte in &digest[..16] {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
    }
    out
}

/// Encode an opaque HMAC-bound pagination cursor scoped to `(owner, scope)`.
#[must_use]
pub fn encode_cursor(service_id: &str, owner: &str, scope: &str, offset: usize) -> String {
    let mac = cursor_mac(service_id, owner, scope, offset);
    let raw = format!("{offset}:{mac}");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

/// Decode and authenticate an opaque pagination cursor against `(owner, scope)`.
pub fn decode_cursor(
    service_id: &str,
    owner: &str,
    scope: &str,
    cursor: &str,
) -> Result<usize, &'static str> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| "invalid_cursor")?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| "invalid_cursor")?;
    let (offset_str, mac) = raw.split_once(':').ok_or("invalid_cursor")?;
    let offset = offset_str.parse::<usize>().map_err(|_| "invalid_cursor")?;
    let expected = cursor_mac(service_id, owner, scope, offset);
    if mac.len() != expected.len()
        || !mac
            .as_bytes()
            .iter()
            .zip(expected.as_bytes())
            .fold(true, |acc, (a, b)| acc & (a == b))
    {
        return Err("invalid_cursor");
    }
    Ok(offset)
}

#[derive(Debug, Default, Deserialize)]
pub struct ListExperimentsQuery {
    pub state: Option<String>,
    pub layer: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ShowExperimentQuery {
    pub revision: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MetricsExperimentQuery {
    pub mode: Option<String>,
    pub provider: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct AssignmentsExperimentQuery {
    pub arm: Option<String>,
    pub source: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ProposalsQuery {
    pub experiment_id: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ApplyExperimentRequest {
    pub spec: ExperimentSpec,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ApproveProposalRequest {
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReasonRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ClearFenceRequest {
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ConcludeExperimentRequest {
    #[serde(default)]
    pub winner_arm: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDebugSessionRequest {
    pub arm: String,
    pub session: NewSessionRequest,
}

fn require_operator(auth: &AuthenticatedProductRequest) -> Option<Response> {
    if auth.principal.role.at_least(AdminRole::Operator) {
        None
    } else {
        Some(error_json(
            StatusCode::FORBIDDEN,
            "permission_denied",
            "operator role required",
        ))
    }
}

/// `GET /api/experiments`
pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Query(query): Query<ListExperimentsQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let state_filter = match query.state.as_deref() {
        Some(raw) if !raw.is_empty() => match ExperimentState::parse(raw) {
            Ok(s) => Some(s),
            Err(e) => {
                return error_json(StatusCode::BAD_REQUEST, "invalid_argument", e.to_string());
            }
        },
        _ => None,
    };
    let layer_filter = match query.layer.as_deref() {
        Some(raw) if !raw.is_empty() => match ExperimentLayer::parse(raw) {
            Ok(l) => Some(l),
            Err(e) => {
                return error_json(StatusCode::BAD_REQUEST, "invalid_argument", e.to_string());
            }
        },
        _ => None,
    };
    let limit = query
        .limit
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let scope = format!(
        "list:{}:{}",
        state_filter.map_or("*", ExperimentState::as_str),
        layer_filter.map_or("*", ExperimentLayer::as_str)
    );
    let offset = match query.cursor.as_deref() {
        Some(c) if !c.is_empty() => {
            match decode_cursor(&state.service_id, &auth.principal.user_id, &scope, c) {
                Ok(off) => off,
                Err(code) => {
                    return error_json(StatusCode::BAD_REQUEST, code, "invalid pagination cursor");
                }
            }
        }
        _ => 0,
    };

    let rows = match store
        .list_experiments(
            &auth.principal.user_id,
            state_filter,
            layer_filter,
            limit + 1,
            offset,
        )
        .await
    {
        Ok(rows) => rows,
        Err(error) => return map_store_error(&error),
    };
    let has_more = rows.len() > limit;
    let page: Vec<_> = rows.into_iter().take(limit).collect();
    let next_cursor = has_more.then(|| {
        encode_cursor(
            &state.service_id,
            &auth.principal.user_id,
            &scope,
            offset + limit,
        )
    });

    let pending_proposals = store
        .list_experiment_proposals(&auth.principal.user_id, None, Some(ProposalState::Pending))
        .await
        .unwrap_or_default();
    let mut pending_by_exp: HashMap<String, usize> = HashMap::new();
    for prop in &pending_proposals {
        *pending_by_exp
            .entry(prop.experiment_id.clone())
            .or_default() += 1;
    }

    let mut items = Vec::with_capacity(page.len());
    for exp in page {
        let spec_val = exp
            .parsed_spec()
            .ok()
            .and_then(|s| serde_json::to_value(s).ok())
            .unwrap_or(Value::Null);
        let assignments = store
            .list_experiment_assignments(&auth.principal.user_id, &exp.id, None, None, 200, 0)
            .await
            .unwrap_or_default();
        let randomized_assigned = assignments
            .iter()
            .filter(|a| a.assignment_source == AssignmentSource::Randomized)
            .count();
        let randomized_exposed = assignments
            .iter()
            .filter(|a| {
                a.assignment_source == AssignmentSource::Randomized
                    && a.exposure_state == crate::store::experiments::ExposureState::Exposed
            })
            .count();
        let pending_count = pending_by_exp.get(&exp.id).copied().unwrap_or(0);
        items.push(json!({
            "experiment": exp,
            "spec": spec_val,
            "pending_proposals": pending_count,
            "randomized_assigned": randomized_assigned,
            "randomized_exposed": randomized_exposed,
        }));
    }

    let floors = policy_floors_from_config(&state.service_config);
    let ai_control_policy = state
        .service_config
        .get(&crate::config::schema::EXPERIMENTS_AI_CONTROL_POLICY);
    no_store_json(json!({
        "experiments": items,
        "next_cursor": next_cursor,
        "pending_proposals_total": pending_proposals.len(),
        "policy": {
            "enabled": floors.enabled,
            "ai_control_policy": ai_control_policy,
            "max_active_experiments": floors.max_active_experiments,
            "hard_min_sessions_per_arm": floors.hard_min_sessions_per_arm,
            "hard_min_days": floors.hard_min_days,
            "hard_srm_alpha": floors.hard_srm_alpha,
        },
    }))
}

/// `POST /api/experiments`
pub async fn apply(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Json(req): Json<ApplyExperimentRequest>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let floors = policy_floors_from_config(&state.service_config);
    let reason = req
        .reason
        .as_deref()
        .filter(|r| !r.trim().is_empty())
        .unwrap_or("declarative spec applied");
    let principal = principal_json(&auth);

    let result = if let Some(expected_rev) = req.expected_revision {
        store
            .update_experiment_draft(
                &auth.principal.user_id,
                expected_rev,
                &req.spec,
                floors,
                ExperimentActorKind::Cli,
                None,
                &principal,
                None,
                reason,
            )
            .await
    } else {
        store
            .apply_experiment_spec(
                &auth.principal.user_id,
                &req.spec,
                floors,
                ExperimentActorKind::Cli,
                &principal,
                reason,
            )
            .await
    };
    match result {
        Ok(experiment) => no_store_json(json!({
            "experiment": experiment,
            "spec": req.spec,
        })),
        Err(error) => map_store_error(&error),
    }
}

/// `GET /api/experiments/{id}`
pub async fn show(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Query(query): Query<ShowExperimentQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let exp = match store.get_experiment(&auth.principal.user_id, &id).await {
        Ok(Some(exp)) => exp,
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "not_found", "unknown experiment"),
        Err(error) => return map_store_error(&error),
    };
    let revision_record = match query.revision {
        Some(rev) => match store
            .get_experiment_revision(&auth.principal.user_id, &id, rev)
            .await
        {
            Ok(Some(rec)) => Some(rec),
            Ok(None) => {
                return error_json(StatusCode::NOT_FOUND, "not_found", "unknown revision");
            }
            Err(error) => return map_store_error(&error),
        },
        None => None,
    };
    let spec: Value = revision_record
        .as_ref()
        .and_then(|r| serde_json::from_str(&r.spec_json).ok())
        .or_else(|| serde_json::from_str(&exp.spec_json).ok())
        .unwrap_or(Value::Null);
    let proposals = store
        .list_experiment_proposals(&auth.principal.user_id, Some(&id), None)
        .await
        .unwrap_or_default();
    let audit_log = store
        .list_experiment_audit_log(&auth.principal.user_id, &id, 50)
        .await
        .unwrap_or_default();
    let decision_snapshots = store
        .list_experiment_decision_snapshots(&auth.principal.user_id, &id)
        .await
        .unwrap_or_default();

    no_store_json(json!({
        "experiment": exp,
        "spec": spec,
        "revision_record": revision_record,
        "proposals": proposals,
        "audit_log": audit_log,
        "decision_snapshots": decision_snapshots,
    }))
}

/// `GET /api/experiments/{id}/metrics`
pub async fn metrics(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Query(query): Query<MetricsExperimentQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let mode = query.mode.as_deref().unwrap_or("preregistered");
    if mode != "preregistered" && mode != "exploratory" {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            "mode must be 'preregistered' or 'exploratory'",
        );
    }
    let provider = query
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let floors = policy_floors_from_config(&state.service_config);
    match store
        .compute_experiment_metrics_report(
            &auth.principal.user_id,
            &id,
            mode,
            provider,
            floors,
            false,
            None,
        )
        .await
    {
        Ok(report) => no_store_json(report),
        Err(error) => map_store_error(&error),
    }
}

/// `GET /api/experiments/{id}/assignments`
pub async fn assignments(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Query(query): Query<AssignmentsExperimentQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    match store.get_experiment(&auth.principal.user_id, &id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "not_found", "unknown experiment"),
        Err(error) => return map_store_error(&error),
    }
    let source_filter = match query.source.as_deref() {
        Some(raw) if !raw.is_empty() => match AssignmentSource::parse(raw) {
            Ok(s) => Some(s),
            Err(e) => {
                return error_json(StatusCode::BAD_REQUEST, "invalid_argument", e.to_string());
            }
        },
        _ => None,
    };
    let arm_filter = query
        .arm
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let limit = query
        .limit
        .unwrap_or(DEFAULT_ASSIGNMENTS_LIMIT)
        .clamp(1, MAX_ASSIGNMENTS_LIMIT);
    let scope = format!(
        "assign:{}:{}:{}",
        id,
        arm_filter.unwrap_or("*"),
        source_filter.map_or("*", AssignmentSource::as_str),
    );
    let offset = match query.cursor.as_deref() {
        Some(c) if !c.is_empty() => {
            match decode_cursor(&state.service_id, &auth.principal.user_id, &scope, c) {
                Ok(off) => off,
                Err(code) => {
                    return error_json(StatusCode::BAD_REQUEST, code, "invalid pagination cursor");
                }
            }
        }
        _ => 0,
    };
    match store
        .list_experiment_assignments(
            &auth.principal.user_id,
            &id,
            arm_filter,
            source_filter,
            limit + 1,
            offset,
        )
        .await
    {
        Ok(rows) => {
            let has_more = rows.len() > limit;
            let page: Vec<_> = rows.into_iter().take(limit).collect();
            let next_cursor = has_more.then(|| {
                encode_cursor(
                    &state.service_id,
                    &auth.principal.user_id,
                    &scope,
                    offset + limit,
                )
            });
            no_store_json(json!({
                "experiment_id": id,
                "assignments": page,
                "next_cursor": next_cursor,
            }))
        }
        Err(error) => map_store_error(&error),
    }
}

/// `GET /api/experiments/proposals`
pub async fn proposals(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Query(query): Query<ProposalsQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let state_filter = match query.state.as_deref() {
        Some(raw) if !raw.is_empty() => match ProposalState::parse(raw) {
            Ok(s) => Some(s),
            Err(e) => {
                return error_json(StatusCode::BAD_REQUEST, "invalid_argument", e.to_string());
            }
        },
        _ => None,
    };
    let exp_filter = query
        .experiment_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match store
        .list_experiment_proposals(&auth.principal.user_id, exp_filter, state_filter)
        .await
    {
        Ok(proposals) => no_store_json(json!({ "proposals": proposals })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/proposals/{proposal_id}/approve`
pub async fn approve_proposal(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(proposal_id): Path<String>,
    body: Option<Json<ApproveProposalRequest>>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let operation_id = req
        .operation_id
        .filter(|o| !o.trim().is_empty())
        .unwrap_or_else(|| format!("human-approve-{proposal_id}"));
    let reason = req
        .reason
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "approved by operator".to_owned());
    let floors = policy_floors_from_config(&state.service_config);
    let input = CommitProposalInput {
        proposal_id,
        owner_user_id: auth.principal.user_id.clone(),
        approver_kind: ExperimentActorKind::HumanUi,
        operation_id,
        reason,
        floors,
    };
    match store.commit_experiment_proposal(&input).await {
        Ok((experiment, proposal)) => no_store_json(json!({
            "experiment": experiment,
            "proposal": proposal,
        })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/proposals/{proposal_id}/reject`
pub async fn reject_proposal(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(proposal_id): Path<String>,
    body: Option<Json<ReasonRequest>>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let reason = body
        .and_then(|Json(r)| r.reason)
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "rejected by operator".to_owned());
    match store
        .reject_experiment_proposal(
            &auth.principal.user_id,
            &proposal_id,
            ExperimentActorKind::HumanUi,
            &reason,
        )
        .await
    {
        Ok(proposal) => no_store_json(json!({ "proposal": proposal })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/{id}/pause`
pub async fn pause(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Option<Json<ReasonRequest>>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let reason = body
        .and_then(|Json(r)| r.reason)
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "paused by operator".to_owned());
    let principal = principal_json(&auth);
    match store
        .pause_experiment(
            &auth.principal.user_id,
            &id,
            None,
            ExperimentActorKind::HumanUi,
            None,
            &principal,
            None,
            &reason,
        )
        .await
    {
        Ok(experiment) => no_store_json(json!({ "experiment": experiment })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/{id}/fence`
pub async fn fence(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Option<Json<ReasonRequest>>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let exp = match store.get_experiment(&auth.principal.user_id, &id).await {
        Ok(Some(exp)) => exp,
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "not_found", "unknown experiment"),
        Err(error) => return map_store_error(&error),
    };
    let reason = body
        .and_then(|Json(r)| r.reason)
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "safety fence activated by operator".to_owned());
    let fenced_cap = json!({
        "layer": exp.layer.as_str(),
        "experiment_id": exp.id,
        "scope": "all_active_sessions",
    });
    let principal = principal_json(&auth);
    match store
        .halt_experiment_safety(
            &auth.principal.user_id,
            &id,
            &fenced_cap,
            ExperimentActorKind::HumanUi,
            None,
            &principal,
            &reason,
        )
        .await
    {
        Ok(experiment) => no_store_json(json!({ "experiment": experiment })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/{id}/clear-fence`
pub async fn clear_fence(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Option<Json<ClearFenceRequest>>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let exp = match store.get_experiment(&auth.principal.user_id, &id).await {
        Ok(Some(exp)) => exp,
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "not_found", "unknown experiment"),
        Err(error) => return map_store_error(&error),
    };
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let reason = req
        .reason
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "safety fence cleared by operator".to_owned());
    let proposal_id = cowboy::model::short_id::mint_s("prop");
    let operation_id = req
        .operation_id
        .filter(|o| !o.trim().is_empty())
        .unwrap_or_else(|| cowboy::model::short_id::mint_l("op"));
    let principal = principal_json(&auth);
    let create = CreateProposalInput {
        proposal_id: proposal_id.clone(),
        experiment_id: exp.id.clone(),
        owner_user_id: auth.principal.user_id.clone(),
        expected_revision: exp.revision,
        spec_sha256: exp.spec_sha256.clone(),
        transition_action: ProposalAction::ClearSafetyFence,
        payload_json: json!({ "reason": reason }).to_string(),
        proposer_kind: ExperimentActorKind::HumanUi,
        proposer_session_id: None,
        origin_principal_json: principal,
    };
    if let Err(error) = store.create_experiment_proposal(&create).await {
        return map_store_error(&error);
    }
    let floors = policy_floors_from_config(&state.service_config);
    let commit = CommitProposalInput {
        proposal_id,
        owner_user_id: auth.principal.user_id.clone(),
        approver_kind: ExperimentActorKind::HumanUi,
        operation_id,
        reason,
        floors,
    };
    match store.commit_experiment_proposal(&commit).await {
        Ok((experiment, proposal)) => no_store_json(json!({
            "experiment": experiment,
            "proposal": proposal,
        })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/{id}/conclude`
pub async fn conclude(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    body: Option<Json<ConcludeExperimentRequest>>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let exp = match store.get_experiment(&auth.principal.user_id, &id).await {
        Ok(Some(exp)) => exp,
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "not_found", "unknown experiment"),
        Err(error) => return map_store_error(&error),
    };
    let req = body.map(|Json(v)| v).unwrap_or_default();
    if let Some(winner) = req.winner_arm.as_deref()
        && let Ok(spec) = exp.parsed_spec()
        && !spec.arms.iter().any(|arm| arm.id == winner)
    {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            format!("unknown winner_arm: {winner}"),
        );
    }
    let reason = req
        .reason
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "concluded by operator".to_owned());
    let floors = policy_floors_from_config(&state.service_config);
    let report = match store
        .compute_experiment_metrics_report(
            &auth.principal.user_id,
            &id,
            "preregistered",
            None,
            floors,
            false,
            None,
        )
        .await
    {
        Ok(r) => r,
        Err(error) => return map_store_error(&error),
    };
    let proposal_id = cowboy::model::short_id::mint_s("prop");
    let operation_id = cowboy::model::short_id::mint_l("op");
    let principal = principal_json(&auth);
    let create = CreateProposalInput {
        proposal_id: proposal_id.clone(),
        experiment_id: exp.id.clone(),
        owner_user_id: auth.principal.user_id.clone(),
        expected_revision: exp.revision,
        spec_sha256: exp.spec_sha256.clone(),
        transition_action: ProposalAction::Conclude,
        payload_json: json!({
            "winner_arm": req.winner_arm,
            "reason": reason,
        })
        .to_string(),
        proposer_kind: ExperimentActorKind::HumanUi,
        proposer_session_id: None,
        origin_principal_json: principal,
    };
    if let Err(error) = store.create_experiment_proposal(&create).await {
        return map_store_error(&error);
    }
    let commit = CommitProposalInput {
        proposal_id,
        owner_user_id: auth.principal.user_id.clone(),
        approver_kind: ExperimentActorKind::HumanUi,
        operation_id,
        reason,
        floors,
    };
    let (experiment, proposal) = match store.commit_experiment_proposal(&commit).await {
        Ok(pair) => pair,
        Err(error) => return map_store_error(&error),
    };

    let verdict = report
        .decision
        .get("decision")
        .or_else(|| report.decision.get("verdict"))
        .and_then(Value::as_str)
        .unwrap_or("diagnostic")
        .to_owned();
    let reasons_json = report
        .decision
        .get("reasons")
        .cloned()
        .unwrap_or_else(|| json!([]))
        .to_string();
    let srm_json = report
        .decision
        .get("srm")
        .cloned()
        .unwrap_or_else(|| json!({}))
        .to_string();
    let snap = ExperimentDecisionSnapshotRecord {
        snapshot_id: cowboy::model::short_id::mint_s("snap"),
        experiment_id: experiment.id.clone(),
        owner_user_hash: salted_owner_hash(&auth.principal.user_id, &experiment.id),
        experiment_revision: experiment.revision,
        analysis_version: report.analysis_version.clone(),
        cutoff_ms: report.cutoff_ms,
        cohort_counts_json: serde_json::to_string(&report.cohort_counts).unwrap_or_default(),
        missingness_json: json!({
            "telemetry_coverage": report.telemetry_coverage,
            "facts_loss_detected": report.facts_loss_detected,
        })
        .to_string(),
        srm_json,
        stats_json: serde_json::to_string(&report.arms).unwrap_or_default(),
        verdict,
        reasons_json,
        created_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    if let Err(error) = store.insert_experiment_decision_snapshot(&snap).await {
        tracing::warn!(%error, experiment_id = %experiment.id, "failed persisting experiment decision snapshot");
    }

    no_store_json(json!({
        "experiment": experiment,
        "proposal": proposal,
        "decision_snapshot": snap,
        "report": report,
    }))
}

/// `GET /api/sessions/{id}/experiments`
pub async fn session_assignments(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    if !session_is_visible(&state.hub, &auth.principal, &id) {
        return error_json(StatusCode::NOT_FOUND, "not_found", "unknown session");
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    match store.list_session_experiment_assignments(&id).await {
        Ok(assignments) => no_store_json(json!({
            "session_id": id,
            "assignments": assignments,
        })),
        Err(error) => map_store_error(&error),
    }
}

/// `POST /api/experiments/{id}/debug-session`
pub async fn create_debug_session(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(mut req): Json<CreateDebugSessionRequest>,
) -> Response {
    if let Some(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(store) = state.store.as_ref() else {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        );
    };
    let exp = match store.get_experiment(&auth.principal.user_id, &id).await {
        Ok(Some(exp)) => exp,
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "not_found", "unknown experiment"),
        Err(error) => return map_store_error(&error),
    };
    if exp.safety_fenced || exp.state == ExperimentState::HaltedSafety {
        return error_json(
            StatusCode::CONFLICT,
            "experiment_safety_fenced",
            "cannot create debug session for a safety-fenced experiment",
        );
    }
    let spec = match exp.parsed_spec() {
        Ok(s) => s,
        Err(error) => return map_store_error(&error),
    };
    if !spec.arms.iter().any(|arm| arm.id == req.arm) {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            format!("unknown arm: {}", req.arm),
        );
    }
    let session_id = req
        .session
        .reserved_id
        .clone()
        .unwrap_or_else(|| state.supervisor.reserve_session_id());
    req.session.reserved_id = Some(session_id.clone());
    state.hub.stage_experiment_debug_pin(
        &session_id,
        DebugPinRequest {
            experiment_id: id,
            arm_id: req.arm,
        },
    );
    let response = api_new_session(
        State(Arc::clone(&state)),
        Extension(auth),
        Json(req.session),
    )
    .await;
    if !response.status().is_success() {
        state.hub.clear_experiment_debug_pin(&session_id);
    }
    response
}

/// Periodic background watcher evaluating rolling operational guardrails,
/// confirmed safety breaches, and call-fact retention for all running experiments.
pub async fn run_guardrail_watcher(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let mut consecutive_breaches: HashMap<String, u32> = HashMap::new();
    let mut tick_count: u64 = 0;
    let interval = std::time::Duration::from_secs(GUARDRAIL_TICK_SECS);
    loop {
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
        if *shutdown.borrow() {
            break;
        }
        tick_count = tick_count.wrapping_add(1);
        let Some(store) = state.store.as_ref() else {
            continue;
        };
        let floors = policy_floors_from_config(&state.service_config);
        evaluate_running_experiments_once(store, floors, &mut consecutive_breaches).await;

        if tick_count.is_multiple_of(RETENTION_TICKS) {
            let retention_days = state
                .service_config
                .get(&crate::config::schema::EXPERIMENTS_FACTS_RETENTION_DAYS)
                .clamp(1, 365);
            if let Err(error) = store.prune_experiment_mcp_call_facts(retention_days).await {
                tracing::warn!(%error, retention_days, "failed pruning expired experiment_mcp_call_facts");
            }
        }
    }
}

/// Run one guardrail evaluation pass across all running experiments.
pub async fn evaluate_running_experiments_once(
    store: &Store,
    floors: ExperimentPolicyFloors,
    consecutive_breaches: &mut HashMap<String, u32>,
) {
    let running = match store.list_running_experiments_all_owners().await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "failed listing running experiments for guardrail evaluation");
            return;
        }
    };
    let active_ids: HashSet<&str> = running.iter().map(|e| e.id.as_str()).collect();
    consecutive_breaches.retain(|id, _| active_ids.contains(id.as_str()));

    for exp in running {
        let Ok(spec) = exp.parsed_spec() else {
            continue;
        };
        let report = match store
            .compute_experiment_metrics_report(
                &exp.owner_user_id,
                &exp.id,
                "preregistered",
                None,
                floors,
                false,
                None,
            )
            .await
        {
            Ok(r) => r,
            Err(error) => {
                tracing::warn!(%error, experiment_id = %exp.id, "guardrail metrics evaluation failed");
                continue;
            }
        };
        if report.confirmed_safety_breaches > 0 {
            let fenced_cap = json!({
                "layer": exp.layer.as_str(),
                "experiment_id": exp.id,
                "scope": "all_active_sessions",
                "trigger": "confirmed_safety_breach",
            });
            if let Err(error) = store
                .halt_experiment_safety(
                    &exp.owner_user_id,
                    &exp.id,
                    &fenced_cap,
                    ExperimentActorKind::AutoGuardrail,
                    None,
                    r#"{"actor":"auto_guardrail"}"#,
                    "confirmed safety breach detected by rolling watcher",
                )
                .await
            {
                tracing::error!(%error, experiment_id = %exp.id, "failed activating automatic safety fence");
            } else {
                tracing::error!(experiment_id = %exp.id, "activated automatic experiment safety fence");
            }
            consecutive_breaches.remove(&exp.id);
            continue;
        }
        if report.guardrail.tripped {
            let count = consecutive_breaches.entry(exp.id.clone()).or_default();
            *count = count.saturating_add(1);
            let required = spec.guardrails.persistence_windows.max(1);
            if *count >= required {
                let reason = format!(
                    "operational guardrail breached across {count} consecutive windows: {}",
                    report.guardrail.reasons.join("; ")
                );
                if let Err(error) = store
                    .pause_experiment(
                        &exp.owner_user_id,
                        &exp.id,
                        Some(exp.revision),
                        ExperimentActorKind::AutoGuardrail,
                        None,
                        r#"{"actor":"auto_guardrail"}"#,
                        None,
                        &reason,
                    )
                    .await
                {
                    tracing::warn!(%error, experiment_id = %exp.id, "failed auto-pausing experiment on operational guardrail");
                } else {
                    tracing::warn!(experiment_id = %exp.id, %reason, "auto-paused experiment due to operational guardrail");
                }
                consecutive_breaches.remove(&exp.id);
            }
        } else {
            consecutive_breaches.remove(&exp.id);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::store::experiments::{
        ArmOverrides, ArmRole, ArmSpec, CowboyMcpOverride, EndpointReadiness,
        ExperimentMcpCallFact, GuardrailsSpec, McpCallMode, McpCallStatus, McpProducerKind,
        McpSafetyFlag, McpServerKind, PlannedCell, PreregistrationSpec, SessionEnrollmentInput,
        TargetingSpec,
    };

    pub(in crate::server) const CONTROL_ENDPOINT: &str = "cowboy_mcp:v1_current";

    pub(in crate::server) fn sample_tool_spec(id: &str) -> ExperimentSpec {
        ExperimentSpec {
            schema: 1,
            id: id.to_owned(),
            name: "Compact Cowboy MCP".to_owned(),
            description: "Compare v1_current vs v2_compact".to_owned(),
            layer: ExperimentLayer::CowboyMcp,
            seed: "seed-v1".to_owned(),
            allocation_mode: Default::default(),
            targeting: TargetingSpec::default(),
            preregistration: PreregistrationSpec {
                primary_metric: "mcp_calls_per_session".to_owned(),
                primary_direction: Default::default(),
                min_relative_gain: 0.10,
                planned_cells: vec![PlannedCell {
                    provider: "codex".to_owned(),
                    model: "*".to_owned(),
                }],
                horizon_days: 7,
                min_sessions_per_arm: 20,
                min_sessions_per_cell_arm: 10,
                non_inferiority_margin: 0.05,
                monitoring_mode: Default::default(),
            },
            arms: vec![
                ArmSpec {
                    id: "control".to_owned(),
                    role: ArmRole::Control,
                    weight_bps: 5_000,
                    overrides: ArmOverrides {
                        cowboy_mcp: Some(CowboyMcpOverride {
                            profile: "v1_current".to_owned(),
                            features: BTreeMap::new(),
                            min_shim_version: None,
                        }),
                        ..Default::default()
                    },
                },
                ArmSpec {
                    id: "v2_compact".to_owned(),
                    role: ArmRole::Treatment,
                    weight_bps: 5_000,
                    overrides: ArmOverrides {
                        cowboy_mcp: Some(CowboyMcpOverride {
                            profile: "v2_compact".to_owned(),
                            features: BTreeMap::new(),
                            min_shim_version: None,
                        }),
                        ..Default::default()
                    },
                },
            ],
            guardrails: GuardrailsSpec::default(),
        }
    }

    #[test]
    fn cursor_is_bound_to_owner_and_scope() {
        let cursor = encode_cursor("svc-1", "owner-a", "list:running:*", 50);
        assert_eq!(
            decode_cursor("svc-1", "owner-a", "list:running:*", &cursor),
            Ok(50)
        );
        // Cross-owner cursor replay is rejected.
        assert_eq!(
            decode_cursor("svc-1", "owner-b", "list:running:*", &cursor),
            Err("invalid_cursor")
        );
        // Cross-scope replay is rejected.
        assert_eq!(
            decode_cursor("svc-1", "owner-a", "list:draft:*", &cursor),
            Err("invalid_cursor")
        );
        // Tampered cursor is rejected.
        assert_eq!(
            decode_cursor("svc-1", "owner-a", "list:running:*", "tampered!!!"),
            Err("invalid_cursor")
        );
    }

    #[test]
    fn lineage_resolution_walks_transitive_edges_and_fails_closed_on_unknown() {
        let hub = Hub::new();
        let make = |id: &str| crate::core::SessionRegistration {
            id: id.into(),
            provider: "codex".into(),
            provider_account_id: Default::default(),
            provider_version: "1".into(),
            provider_generation_digest: "gen".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: id.into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner-a".into()),
            owner_username: Some("alice".into()),
        };
        hub.create_session(make("root"));
        hub.create_session(make("child"));
        hub.create_session(make("grandchild"));
        hub.record_auth_parent("child", "root", true);
        hub.record_auth_parent("grandchild", "child", false);

        let lineage = resolve_lineage_session_ids(&hub, "grandchild").unwrap();
        assert!(lineage.iter().any(|id| id == "grandchild"));
        assert!(lineage.iter().any(|id| id == "child"));
        assert!(lineage.iter().any(|id| id == "root"));

        // Unknown / missing session fails closed instead of pretending to be an unrelated root.
        assert_eq!(
            resolve_lineage_session_ids(&hub, "purged-missing"),
            Err("lineage_unknown")
        );
    }

    #[test]
    fn experiment_spec_document_parses_both_json_and_toml() {
        let spec = sample_tool_spec("spec-parse-test");
        let json_doc = serde_json::to_string_pretty(&spec).unwrap();
        let from_json =
            crate::config::parse_experiment_spec_document(&json_doc, Some("exp.json")).unwrap();
        assert_eq!(from_json.id, "spec-parse-test");

        let toml_doc = r#"
schema = 1
id = "toml-parse-test"
name = "TOML Spec"
layer = "cowboy_mcp"
seed = "seed-toml"

[preregistration]
primary_metric = "mcp_calls_per_session"

[[arms]]
id = "control"
role = "control"
weight_bps = 5000
[arms.overrides.cowboy_mcp]
profile = "v1_current"

[[arms]]
id = "v2_compact"
role = "treatment"
weight_bps = 5000
[arms.overrides.cowboy_mcp]
profile = "v2_compact"
"#;
        let from_toml =
            crate::config::parse_experiment_spec_document(toml_doc, Some("exp.toml")).unwrap();
        assert_eq!(from_toml.id, "toml-parse-test");
        assert_eq!(from_toml.arms.len(), 2);
    }

    #[tokio::test]
    async fn guardrail_watcher_activates_instant_safety_fence_on_confirmed_breach() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        store
            .insert_user(&crate::store::ProductUser {
                id: owner.into(),
                username: "alice".into(),
                password_algo: "fixture".into(),
                password_hash: "unused".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await
            .unwrap();

        let floors = ExperimentPolicyFloors::default();
        let spec = sample_tool_spec("guardrail-fence-test");
        let created = store
            .create_experiment(
                owner,
                &spec,
                floors,
                ExperimentActorKind::Cli,
                None,
                r#"{"user":"alice"}"#,
                None,
                "setup",
            )
            .await
            .unwrap();
        let prop = store
            .create_experiment_proposal(&CreateProposalInput {
                proposal_id: "prop-start-1".into(),
                experiment_id: created.id.clone(),
                owner_user_id: owner.into(),
                expected_revision: created.revision,
                spec_sha256: created.spec_sha256.clone(),
                transition_action: ProposalAction::Start,
                payload_json: "{}".into(),
                proposer_kind: ExperimentActorKind::HumanUi,
                proposer_session_id: None,
                origin_principal_json: r#"{"user":"alice"}"#.into(),
            })
            .await
            .unwrap();
        store
            .commit_experiment_proposal(&CommitProposalInput {
                proposal_id: prop.proposal_id,
                owner_user_id: owner.into(),
                approver_kind: ExperimentActorKind::HumanUi,
                operation_id: "op-start-1".into(),
                reason: "start".into(),
                floors,
            })
            .await
            .unwrap();

        let hub = Hub::new();
        let meta = crate::core::Hub::prepare_session(crate::core::SessionRegistration {
            id: "sess-fence-1".into(),
            provider: "codex".into(),
            provider_account_id: Default::default(),
            provider_version: "1".into(),
            provider_generation_digest: "gen".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "s1".into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: Some("alice".into()),
        });
        let mut readiness = BTreeMap::new();
        readiness.insert(CONTROL_ENDPOINT.into(), EndpointReadiness::ready());
        readiness.insert("cowboy_mcp:v2_compact".into(), EndpointReadiness::ready());
        let enrollment = SessionEnrollmentInput {
            enabled: true,
            endpoint_readiness: readiness,
            ..Default::default()
        };
        let assignments = store
            .insert_session_with_enrollment(&meta, Some(&enrollment))
            .await
            .unwrap();
        assert_eq!(assignments.len(), 1);
        let session_created_at_ms = assignments[0].session_created_at_ms;
        let _ = hub;

        // Emit one confirmed safety breach fact for the enrolled session.
        let now = chrono::Utc::now().timestamp_millis();
        let fact = ExperimentMcpCallFact {
            agent_no: 1,
            session_id: meta.id.clone(),
            session_created_at_ms,
            producer_kind: McpProducerKind::ControllerAgentApi,
            event_id: "evt-safety-1".into(),
            subagent_id: None,
            occurred_at_ms: now,
            ingested_at_ms: now,
            provider: "codex".into(),
            model_bucket: "gpt-5".into(),
            server: McpServerKind::Cowboy,
            tool_name: "cowboy_execute".into(),
            mode: McpCallMode::Execute,
            inner_op: "other".into(),
            inner_call_bucket: "1".into(),
            help_topic: None,
            is_repeat_help: false,
            is_paginated: false,
            discovery_source: None,
            status: McpCallStatus::Error,
            error_code: Some("unauthorized_mutation".into()),
            truncated: false,
            response_bytes: 128,
            duration_ms: 15,
            safety_flag: Some(McpSafetyFlag::UnauthorizedMutation),
        };
        store
            .insert_experiment_mcp_call_facts_batch(&[fact])
            .await
            .unwrap();

        let mut consecutive = HashMap::new();
        evaluate_running_experiments_once(&store, floors, &mut consecutive).await;

        let after = store
            .get_experiment(owner, &created.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after.state, ExperimentState::HaltedSafety);
        assert!(after.safety_fenced);

        let fences = store
            .active_safety_fences_for_session(&meta.id, ExperimentLayer::CowboyMcp)
            .await
            .unwrap();
        assert_eq!(fences.len(), 1);
        assert_eq!(fences[0].0, created.id);
    }
}
