//! Owner-only Portolan B P10 profile HTTP handlers and shared Portolan
//! plan/apply helpers (`placement_profile`, `call_policy`, `environment_profile`,
//! `req-v2a108`).

use super::{error_response, no_store_json, require_owner, require_store};
use crate::digest::hex_sha256;
use crate::portolan::compiler::{
    self, Context as PortolanContext, Plan as PortolanPlan, Resolution, canonical,
    p10::{build_p10_files, resolve_p10_effects},
};
use crate::server::*;
use crate::store::p10_management::{
    NewP10ProfileBinding, P10BindingTargetKind, P10ManagementProfileRecord, P10ProfileKind,
    P10ProfileWriteOutcome, PutP10ManagementProfile,
};
use crate::store::portolan::{BlueprintCommit, Confirmation};
use serde_json::{Value, json};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListProfilesQuery {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetProfileQuery {
    #[serde(default)]
    pub revision: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutProfileRequest {
    pub expected_revision: i64,
    pub operation_id: String,
    pub fields: Value,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub ceiling: Option<Value>,
    #[serde(default)]
    pub base: Option<i64>,
    #[serde(default)]
    pub plan_digest: Option<String>,
    #[serde(default)]
    pub step_up_expires_ms: Option<i64>,
    #[serde(default)]
    pub step_up_proof_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveProfileRequest {
    pub expected_revision: i64,
    pub operation_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindProfileRequest {
    pub target_kind: P10BindingTargetKind,
    pub target_id: String,
    pub target_revision: i64,
    pub profile_revision: i64,
    pub payload_digest: String,
}

/// Resolved Portolan plan output shared between HTTP and MCP `matrix_execute`.
pub struct StagedP10Plan {
    pub plan: PortolanPlan,
    pub base: i64,
    pub head_revision: i64,
    pub dependency_revisions: BTreeMap<String, i64>,
    pub files: compiler::files::Files,
    pub context: PortolanContext,
}

/// Build the live Portolan compiler `Context` for a P10 Portolan B profile,
/// including exact base watermark, head revision, dependency revisions, and
/// closed-schema narrowing/widening effect resolution.
fn plan_err<E: std::fmt::Display>(code: &'static str) -> impl FnOnce(E) -> &'static str {
    move |error| {
        tracing::debug!(%error, code, "p10 profile plan failed");
        code
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn build_p10_plan(
    store: &Store,
    owner: &str,
    human: bool,
    kind: P10ProfileKind,
    slug: &str,
    fields: &Value,
    dependencies: &[String],
    ceiling: Option<&Value>,
) -> Result<StagedP10Plan, &'static str> {
    let files =
        build_p10_files(kind, slug, fields, dependencies).map_err(plan_err("invalid_profile"))?;
    let candidate = compiler::validate(&files).map_err(compiler_error_code)?;
    let key = format!("{}/{slug}", kind.portolan_kind());
    let base = store
        .p10_portolan_watermark()
        .await
        .map_err(plan_err("unavailable"))?;
    let current = store
        .p10_get_management_profile(owner, kind, slug, None)
        .await
        .map_err(plan_err("unavailable"))?;
    let head_revision = current.as_ref().map_or(0, |r| r.revision);
    let prev_val: Option<Value> = current
        .as_ref()
        .filter(|r| !r.archived)
        .map(|r| serde_json::from_str(&r.payload_json))
        .transpose()
        .map_err(plan_err("unavailable"))?;

    let mut ctx = PortolanContext {
        owner: owner.to_owned(),
        base: u64::try_from(base.max(0)).unwrap_or(0),
        human,
        ..Default::default()
    };
    if let Some(prev) = &prev_val {
        let prev_doc = json!({
            "version": 1,
            "kind": kind.portolan_kind(),
            "id": slug,
            "fields": prev,
        });
        ctx.originals.insert(key.clone(), prev_doc);
    }
    ctx.policy.insert(
        key.clone(),
        u64::try_from(head_revision.max(0)).unwrap_or(0),
    );

    let mut dependency_revisions = BTreeMap::new();
    for dep in dependencies {
        let Some((dep_kind_str, dep_slug)) = dep.split_once('/') else {
            return Err("invalid_dependency");
        };
        let dep_kind =
            P10ProfileKind::parse(dep_kind_str).map_err(plan_err("invalid_dependency"))?;
        let dep_rec = store
            .p10_get_management_profile(owner, dep_kind, dep_slug, None)
            .await
            .map_err(plan_err("unavailable"))?
            .filter(|r| !r.archived)
            .ok_or("missing_dependency")?;
        ctx.current
            .insert(dep.clone(), dep_rec.payload_digest.clone());
        ctx.policy.insert(
            dep.clone(),
            u64::try_from(dep_rec.revision.max(0)).unwrap_or(0),
        );
        dependency_revisions.insert(dep.clone(), dep_rec.revision);
    }

    let (before_fx, after_fx, bounds, incomparable) =
        resolve_p10_effects(kind.portolan_kind(), prev_val.as_ref(), fields, ceiling)
            .map_err(compiler_error_code)?;
    if incomparable {
        ctx.incomparable.insert(key.clone());
    }
    ctx.resolved.insert(
        key.clone(),
        Resolution::without_admissions(
            candidate.revision(&key).ok_or("invalid_profile")?,
            before_fx,
            after_fx,
            Some(bounds),
        ),
    );
    ctx.writable.insert(key);

    let plan = compiler::plan(&files, &ctx).map_err(compiler_error_code)?;
    Ok(StagedP10Plan {
        plan,
        base,
        head_revision,
        dependency_revisions,
        files,
        context: ctx,
    })
}

fn compiler_error_code(err: compiler::Error) -> &'static str {
    match err.0 {
        1 | 5 => "invalid_profile",
        7 => "sensitive_content_rejected",
        8 => "invalid_dependency",
        9 => "out_of_bounds",
        10 => "plan_drift_conflict",
        _ => "profile_rejected",
    }
}

fn profile_view(rec: &P10ManagementProfileRecord) -> Value {
    let payload: Value = serde_json::from_str(&rec.payload_json).unwrap_or(Value::Null);
    json!({
        "kind": rec.kind,
        "portolan_kind": rec.kind.portolan_kind(),
        "slug": rec.slug,
        "revision": rec.revision,
        "payload": payload,
        "payload_digest": rec.payload_digest,
        "archived": rec.archived,
        "created_at_ms": rec.created_at_ms,
        "operation_id": rec.operation_id,
    })
}

pub async fn api_list_profiles(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Query(query): Query<ListProfilesQuery>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), false) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let kind = match query.kind.as_deref() {
        Some(raw) => match P10ProfileKind::parse(raw) {
            Ok(k) => Some(k),
            Err(_) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_profile_kind",
                    "Unknown P10 profile kind",
                );
            }
        },
        None => None,
    };
    match store
        .p10_list_management_profile_heads(&auth.principal.user_id, kind, query.include_archived)
        .await
    {
        Ok(rows) => {
            let profiles: Vec<Value> = rows.iter().map(profile_view).collect();
            let base = store.p10_portolan_watermark().await.unwrap_or(0);
            no_store_json(
                StatusCode::OK,
                &json!({ "base": base, "profiles": profiles }),
            )
        }
        Err(error) => {
            tracing::warn!(%error, "list p10 profiles failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "profiles_list_failed",
                "Could not list P10 profiles",
            )
        }
    }
}

pub async fn api_get_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Path((kind_raw, slug)): Path<(String, String)>,
    Query(query): Query<GetProfileQuery>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), false) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let Ok(kind) = P10ProfileKind::parse(&kind_raw) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile_kind",
            "Unknown P10 profile kind",
        );
    };
    match store
        .p10_get_management_profile(&auth.principal.user_id, kind, &slug, query.revision)
        .await
    {
        Ok(Some(rec)) => no_store_json(StatusCode::OK, &json!({ "profile": profile_view(&rec) })),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "profile_not_found",
            "Profile not found",
        ),
        Err(_) => error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile_lookup",
            "Invalid profile lookup",
        ),
    }
}

async fn commit_staged_profile(
    store: &Store,
    auth: &AuthenticatedProductRequest,
    staged: &StagedP10Plan,
    req: &PutP10ManagementProfile,
    body: &PutProfileRequest,
    now_ms: i64,
) -> Result<P10ProfileWriteOutcome, Box<Response>> {
    let outcome = if staged.plan.requires_step_up {
        let Some(session) = auth.cookie_session.as_ref() else {
            return Err(Box::new(error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Fresh Cardea browser session step-up is required for widening edits",
            )));
        };
        let Some(expires_ms) = body.step_up_expires_ms.filter(|e| *e > now_ms) else {
            return Err(Box::new(error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Fresh Cardea step-up expiry is required",
            )));
        };
        let Some(proof_id) = body.step_up_proof_id.as_deref().filter(|p| !p.is_empty()) else {
            return Err(Box::new(error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Fresh Cardea step-up proof is required",
            )));
        };
        let owner = auth.principal.user_id.as_str();
        let commit = BlueprintCommit {
            confirmation: Some(Confirmation {
                owner,
                digest: &staged.plan.digest,
                session,
                expires_ms,
            }),
            base: staged.base,
            digest: &staged.plan.digest,
        };
        let auth_req = crate::store::portolan::authorization::Request {
            purpose: crate::store::portolan::authorization::Purpose::Blueprint,
            session: session.clone(),
            current: Box::new(|| true),
            digest: staged.plan.digest.clone(),
            proof_expires_ms: Some(expires_ms),
            proof: Some(proof_id.to_owned()),
            registry_revision: None,
        };
        crate::store::portolan::authorization::authorized(
            auth_req,
            store.p10_put_management_profile(req, Some(commit)),
        )
        .await
    } else {
        store.p10_put_management_profile(req, None).await
    };
    outcome.map_err(|error| {
        let msg = error.to_string();
        let (status, code) = if msg.contains("stale_confirmation")
            || msg.contains("confirmation")
            || msg.contains("step-up")
            || msg.contains("authorization changed")
        {
            (StatusCode::PRECONDITION_REQUIRED, "cardea_step_up_required")
        } else if msg.contains("operation_reused") || msg.contains("stale_base") {
            (StatusCode::CONFLICT, "operation_conflict")
        } else {
            (StatusCode::BAD_REQUEST, "profile_write_failed")
        };
        Box::new(error_response(status, code, "Could not save P10 profile"))
    })
}

pub async fn api_put_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Path((kind_raw, slug)): Path<(String, String)>,
    Json(body): Json<PutProfileRequest>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), false) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let Ok(kind) = P10ProfileKind::parse(&kind_raw) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile_kind",
            "Unknown P10 profile kind",
        );
    };
    let owner = auth.principal.user_id.as_str();
    let staged = match build_p10_plan(
        store,
        owner,
        auth.is_person(),
        kind,
        &slug,
        &body.fields,
        &body.dependencies,
        body.ceiling.as_ref(),
    )
    .await
    {
        Ok(s) => s,
        Err(code) => {
            let status = match code {
                "out_of_bounds" | "sensitive_content_rejected" => StatusCode::FORBIDDEN,
                "plan_drift_conflict" => StatusCode::CONFLICT,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            return error_response(status, code, "Profile validation or authority check failed");
        }
    };
    if let Some(expected_base) = body.base
        && expected_base != staged.base
    {
        return error_response(
            StatusCode::CONFLICT,
            "stale_base",
            "Portolan base revision changed before apply",
        );
    }
    if staged.head_revision != body.expected_revision {
        return error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            format!(
                "Expected revision {}, current is {}",
                body.expected_revision, staged.head_revision
            ),
        );
    }
    if let Some(ref approved) = body.plan_digest
        && compiler::recheck(&staged.files, &staged.context, approved).is_err()
    {
        return error_response(
            StatusCode::CONFLICT,
            "plan_drift_conflict",
            "Plan digest no longer matches live state or dependencies",
        );
    }
    if staged.plan.requires_step_up && !auth.is_person() {
        return error_response(
            StatusCode::FORBIDDEN,
            "cardea_step_up_required",
            "Widening or creating a P10 profile requires a Human with fresh Cardea step-up",
        );
    }
    let payload_json = canonical(&body.fields);
    let payload_digest = hex_sha256(payload_json.as_bytes());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let agent_session = match &auth.caller {
        crate::prompt_origin::RequestCaller::Agent { session_id } => Some(session_id.clone()),
        _ => None,
    };
    let req = PutP10ManagementProfile {
        owner_user_id: owner.to_owned(),
        kind,
        slug,
        expected_revision: body.expected_revision,
        payload_json,
        payload_digest,
        archived: false,
        operation_id: body.operation_id.clone(),
        agent_session,
        portolan_base: body.base,
        portolan_digest: Some(staged.plan.digest.clone()),
        privileged: staged.plan.requires_step_up,
        now_ms,
    };
    match commit_staged_profile(store, auth, &staged, &req, &body, now_ms).await {
        Ok(P10ProfileWriteOutcome::Applied(rec)) => no_store_json(
            StatusCode::OK,
            &json!({
                "status": "committed",
                "replayed": false,
                "plan_digest": staged.plan.digest,
                "requires_step_up": staged.plan.requires_step_up,
                "profile": profile_view(&rec),
            }),
        ),
        Ok(P10ProfileWriteOutcome::Replayed(rec)) => no_store_json(
            StatusCode::OK,
            &json!({
                "status": "committed",
                "replayed": true,
                "plan_digest": staged.plan.digest,
                "requires_step_up": staged.plan.requires_step_up,
                "profile": profile_view(&rec),
            }),
        ),
        Ok(P10ProfileWriteOutcome::Conflict { current_revision }) => error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            format!("Profile revision conflict (current={current_revision})"),
        ),
        Err(resp) => *resp,
    }
}

pub async fn api_archive_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Path((kind_raw, slug)): Path<(String, String)>,
    Json(body): Json<ArchiveProfileRequest>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), true) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let Ok(kind) = P10ProfileKind::parse(&kind_raw) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile_kind",
            "Unknown P10 profile kind",
        );
    };
    let owner = auth.principal.user_id.as_str();
    let Some(current) = store
        .p10_get_management_profile(owner, kind, &slug, None)
        .await
        .ok()
        .flatten()
    else {
        return error_response(
            StatusCode::NOT_FOUND,
            "profile_not_found",
            "Profile not found",
        );
    };
    if current.revision != body.expected_revision {
        return error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            "Expected revision does not match current head",
        );
    }
    let req = PutP10ManagementProfile {
        owner_user_id: owner.to_owned(),
        kind,
        slug,
        expected_revision: body.expected_revision,
        payload_json: current.payload_json,
        payload_digest: current.payload_digest,
        archived: true,
        operation_id: body.operation_id,
        agent_session: None,
        portolan_base: None,
        portolan_digest: None,
        privileged: false,
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    match store.p10_put_management_profile(&req, None).await {
        Ok(P10ProfileWriteOutcome::Applied(rec)) | Ok(P10ProfileWriteOutcome::Replayed(rec)) => {
            no_store_json(
                StatusCode::OK,
                &json!({ "status": "archived", "profile": profile_view(&rec) }),
            )
        }
        Ok(P10ProfileWriteOutcome::Conflict { .. }) => error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            "Profile revision conflict",
        ),
        Err(_) => error_response(
            StatusCode::BAD_REQUEST,
            "profile_archive_failed",
            "Could not archive profile",
        ),
    }
}

pub async fn api_bind_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Path((kind_raw, slug)): Path<(String, String)>,
    Json(body): Json<BindProfileRequest>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), false) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let Ok(kind) = P10ProfileKind::parse(&kind_raw) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile_kind",
            "Unknown P10 profile kind",
        );
    };
    let req = NewP10ProfileBinding {
        owner_user_id: auth.principal.user_id.clone(),
        target_kind: body.target_kind,
        target_id: body.target_id,
        target_revision: body.target_revision,
        profile_kind: kind,
        profile_slug: slug,
        profile_revision: body.profile_revision,
        payload_digest: body.payload_digest,
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    match store.p10_bind_profile_revision(&req).await {
        Ok(binding) => no_store_json(StatusCode::CREATED, &json!({ "binding": binding })),
        Err(error) => {
            let msg = error.to_string();
            let status = if msg.contains("not_found") {
                StatusCode::NOT_FOUND
            } else if msg.contains("mismatch") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            error_response(
                status,
                "profile_bind_failed",
                "Could not bind profile revision",
            )
        }
    }
}
