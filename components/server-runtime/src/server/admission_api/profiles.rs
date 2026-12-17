//! Owner-only Portolan B P10 profile HTTP handlers and shared Portolan
//! plan/apply helpers (`placement_profile`, `call_policy`, `environment_profile`,
//! `project_environment`, `req-v2a108`).
//!
//! All privileged writes (creating, widening, archiving, or unconstrained/widening
//! binding) require real server-verified Cardea WebAuthn step-up via
//! `preferences::step_up::authorize` bound strictly to `(base, plan_digest)`.

use super::{error_response, no_store_json, require_owner, require_store};
use crate::digest::hex_sha256;
use crate::portolan::compiler::{
    self, Context as PortolanContext, Plan as PortolanPlan, Resolution, canonical,
    p10::{
        build_p10_files, is_p10_binding_strictly_narrowing, record_ceiling_policy,
        resolve_p10_archive_effects, resolve_p10_effects,
    },
};
use crate::server::*;
use crate::store::p10_management::{
    EnvironmentWriteRefusal, NewP10ProfileBinding, P10BindingTargetKind,
    P10ManagementProfileRecord, P10ProfileDependency, P10ProfileKind, P10ProfileWriteOutcome,
    PutP10ManagementProfile, compute_profile_payload_digest,
};
use crate::store::portolan::{
    BlueprintCommit, Confirmation,
    authorization::{Purpose, Request as PortolanAuthRequest, authorized},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct PutProfileRequest {
    pub expected_revision: i64,
    pub operation_id: String,
    pub fields: Value,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub base: Option<i64>,
    #[serde(default)]
    pub plan_digest: Option<String>,
    #[serde(default)]
    pub step_up: Option<preferences::step_up::StepUp>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct ArchiveProfileRequest {
    pub expected_revision: i64,
    pub operation_id: String,
    #[serde(default)]
    pub base: Option<i64>,
    #[serde(default)]
    pub plan_digest: Option<String>,
    #[serde(default)]
    pub step_up: Option<preferences::step_up::StepUp>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct BindProfileRequest {
    pub target_kind: P10BindingTargetKind,
    pub target_id: String,
    pub target_revision: i64,
    pub profile_revision: i64,
    pub payload_digest: String,
    pub operation_id: String,
    #[serde(default)]
    pub base: Option<i64>,
    #[serde(default)]
    pub step_up: Option<preferences::step_up::StepUp>,
}

pub struct StagedP10Plan {
    pub plan: PortolanPlan,
    pub base: i64,
    pub head_revision: i64,
    pub resolved_dependencies: Vec<P10ProfileDependency>,
    pub dependency_revisions: BTreeMap<String, i64>,
    pub ceiling_revisions: BTreeMap<String, u64>,
    pub files: compiler::files::Files,
    pub context: PortolanContext,
}

pub fn compiler_error_code(err: compiler::Error) -> &'static str {
    match err.0 {
        5 => "invalid_profile_schema",
        7 => "sensitive_content_rejected",
        8 => "unresolved_or_cyclic_reference",
        9 => "out_of_bounds",
        10 => "plan_drift_conflict",
        _ => "invalid_profile",
    }
}

/// Why a project environment cannot be written, as `{error, message, …}` with
/// the offending field. Other kinds have no such answer.
pub async fn environment_refusal(
    store: &Store,
    owner: &str,
    kind: P10ProfileKind,
    slug: &str,
    fields: &Value,
) -> Result<Option<Value>, &'static str> {
    if kind != P10ProfileKind::ProjectEnvironment {
        return Ok(None);
    }
    Ok(store
        .p10_environment_write_refusal(owner, slug, fields)
        .await
        .map_err(plan_err("unavailable"))?
        .map(|refusal| match refusal {
            EnvironmentWriteRefusal::Invalid(refused) => json!({
                "error": "invalid_environment",
                "message": refused.to_string(),
                "field": refused.field,
                "reason": refused.reason,
            }),
            EnvironmentWriteRefusal::RollbackReleaseUnverified => json!({
                "error": "rollback_release_unverified",
                "message": "The release a rollback would select cannot read project environments yet; retry after the next Controller deployment",
            }),
            EnvironmentWriteRefusal::AlreadyConfigured { slug } => json!({
                "error": "project_already_configured",
                "message": "Another document configures this project; edit that one",
                "slug": slug,
            }),
        }))
}

fn plan_err<E: std::fmt::Display>(code: &'static str) -> impl FnOnce(E) -> &'static str {
    move |error| {
        tracing::debug!(%error, code, "p10 profile plan failed");
        code
    }
}

fn actor_id_for(auth: &AuthenticatedProductRequest) -> String {
    match &auth.caller {
        crate::prompt_origin::RequestCaller::Agent { session_id } => {
            format!("agent:{session_id}")
        }
        crate::prompt_origin::RequestCaller::Person => {
            format!("person:{}", auth.principal.user_id)
        }
        other => format!("{other:?}:{}", auth.principal.user_id),
    }
}

/// Build and validate a Portolan B plan for a P10 profile edit against live DB
/// state, durable authoritative `[host, owner, user]` ceilings, and exact
/// dependency head revisions.
pub async fn build_p10_plan(
    store: &Store,
    owner: &str,
    human: bool,
    kind: P10ProfileKind,
    slug: &str,
    fields: &Value,
    dependencies: &[String],
) -> Result<StagedP10Plan, &'static str> {
    let mut sorted_deps = dependencies.to_vec();
    sorted_deps.sort();
    let files =
        build_p10_files(kind, slug, fields, &sorted_deps).map_err(plan_err("invalid_profile"))?;
    let candidate = compiler::validate(&files).map_err(compiler_error_code)?;
    let key = format!("{}/{slug}", kind.portolan_kind());
    let ceilings = store
        .p10_authoritative_ceilings(owner)
        .await
        .map_err(plan_err("ceiling_unavailable"))?;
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
    record_ceiling_policy(&mut ctx.policy, &ceilings);
    let ceiling_revisions = BTreeMap::from([
        ("host".into(), ceilings.host_revision),
        ("owner".into(), ceilings.owner_revision),
        ("user".into(), ceilings.user_revision),
    ]);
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

    let mut resolved_dependencies = Vec::with_capacity(sorted_deps.len());
    let mut dependency_revisions = BTreeMap::new();
    for dep in &sorted_deps {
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
        resolved_dependencies.push(P10ProfileDependency {
            kind: dep_kind,
            slug: dep_slug.to_owned(),
            revision: dep_rec.revision,
        });
    }

    let (before_fx, after_fx, bounds, incomparable) =
        resolve_p10_effects(kind.portolan_kind(), prev_val.as_ref(), fields, &ceilings)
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
        resolved_dependencies,
        dependency_revisions,
        ceiling_revisions,
        files,
        context: ctx,
    })
}

async fn build_p10_archive_plan(
    store: &Store,
    owner: &str,
    current: &P10ManagementProfileRecord,
) -> Result<(PortolanPlan, i64), &'static str> {
    let ceilings = store
        .p10_authoritative_ceilings(owner)
        .await
        .map_err(plan_err("ceiling_unavailable"))?;
    let base = store
        .p10_portolan_watermark()
        .await
        .map_err(plan_err("unavailable"))?;
    let cur_val: Value =
        serde_json::from_str(&current.payload_json).map_err(plan_err("unavailable"))?;
    let dep_refs: Vec<String> = current
        .dependencies
        .iter()
        .map(P10ProfileDependency::portolan_ref)
        .collect();
    let files = build_p10_files(current.kind, &current.slug, &cur_val, &dep_refs)
        .map_err(plan_err("invalid_profile"))?;
    let candidate = compiler::validate(&files).map_err(compiler_error_code)?;
    let key = format!("{}/{}", current.kind.portolan_kind(), current.slug);
    let mut ctx = PortolanContext {
        owner: owner.to_owned(),
        base: u64::try_from(base.max(0)).unwrap_or(0),
        human: true,
        ..Default::default()
    };
    record_ceiling_policy(&mut ctx.policy, &ceilings);
    ctx.policy.insert(
        key.clone(),
        u64::try_from(current.revision.max(0)).unwrap_or(0),
    );
    ctx.policy.insert("archive".into(), 1);
    for dep in &current.dependencies {
        let dep_ref = dep.portolan_ref();
        if let Ok(Some(dep_rec)) = store
            .p10_get_management_profile(owner, dep.kind, &dep.slug, Some(dep.revision))
            .await
        {
            ctx.current.insert(dep_ref.clone(), dep_rec.payload_digest);
            ctx.policy
                .insert(dep_ref, u64::try_from(dep.revision.max(0)).unwrap_or(0));
        }
    }
    let (before_fx, after_fx, bounds, incomparable) =
        resolve_p10_archive_effects(current.kind.portolan_kind(), &cur_val, &ceilings)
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
    Ok((plan, base))
}

fn profile_view(rec: &P10ManagementProfileRecord) -> Value {
    let payload: Value = serde_json::from_str(&rec.payload_json).unwrap_or(Value::Null);
    json!({
        "kind": rec.kind,
        "portolan_kind": rec.kind.portolan_kind(),
        "slug": rec.slug,
        "revision": rec.revision,
        "payload": payload,
        "dependencies": rec.dependencies,
        "payload_digest": rec.payload_digest,
        "archived": rec.archived,
        "created_at_ms": rec.created_at_ms,
        "operation_id": rec.operation_id,
    })
}

enum StepUpResult {
    Challenge(Response),
    Verified(Box<PortolanAuthRequest>),
}

/// Enforce real server-side Cardea WebAuthn Begin/Confirm step-up bound
/// strictly to `(owner, session_id, base, plan_digest)`.
async fn authorize_p10_step_up(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    challenges: &preferences::Challenges,
    peer: Option<std::net::SocketAddr>,
    base: i64,
    plan_digest: &str,
    step_up: Option<&preferences::step_up::StepUp>,
) -> Result<StepUpResult, Box<Response>> {
    if !auth.is_person() {
        return Err(Box::new(error_response(
            StatusCode::FORBIDDEN,
            "cardea_step_up_required",
            "Widening, creating, archiving, or unconstrained binding requires a Human with Cardea step-up",
        )));
    }
    let Some(step) = step_up else {
        return Err(Box::new(no_store_json(
            StatusCode::PRECONDITION_REQUIRED,
            &json!({
                "error": {
                    "code": "cardea_step_up_required",
                    "message": "Fresh Cardea WebAuthn step-up is required",
                },
                "base": base,
                "plan_digest": plan_digest,
            }),
        )));
    };
    let owner = auth.principal.user_id.as_str();
    let session_id = auth
        .cookie_session
        .as_ref()
        .map(|s| s.session_id.as_str())
        .unwrap_or("");
    let scoped = hex_sha256(canonical(&json!([owner, session_id, base, plan_digest])).as_bytes());
    match preferences::step_up::authorize(
        state,
        auth,
        challenges,
        peer,
        scoped,
        step,
        Purpose::Blueprint,
    )
    .await
    {
        Ok(preferences::step_up::Proof::Challenge(mut challenge_json)) => {
            if let Some(obj) = challenge_json.as_object_mut() {
                obj.insert("base".into(), json!(base));
                obj.insert("plan_digest".into(), json!(plan_digest));
            }
            Ok(StepUpResult::Challenge(no_store_json(
                StatusCode::OK,
                &challenge_json,
            )))
        }
        Ok(preferences::step_up::Proof::Verified(mut req)) => {
            req.digest = plan_digest.to_owned();
            Ok(StepUpResult::Verified(req))
        }
        Err(code) => Err(Box::new(error_response(
            StatusCode::PRECONDITION_REQUIRED,
            if code == "step_up_required" {
                "cardea_step_up_required"
            } else {
                code
            },
            "Cardea WebAuthn step-up verification failed",
        ))),
    }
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
            let base = store.p10_portolan_watermark().await.unwrap_or(0);
            let profiles: Vec<Value> = rows.iter().map(profile_view).collect();
            no_store_json(
                StatusCode::OK,
                &json!({ "base": base, "profiles": profiles }),
            )
        }
        Err(_) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "profile_list_failed",
            "Could not load P10 profiles",
        ),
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

fn map_store_write_error(error: anyhow::Error) -> Response {
    let msg = error.to_string();
    let (status, code) = if msg.contains("stale_confirmation")
        || msg.contains("confirmation")
        || msg.contains("step-up")
        || msg.contains("authorization changed")
    {
        (StatusCode::PRECONDITION_REQUIRED, "cardea_step_up_required")
    } else if msg.contains("operation_reused")
        || msg.contains("stale_base")
        || msg.contains("dependency_drift")
        || msg.contains("profile_in_use")
        || msg.contains("profile_archived")
        || msg.contains("binding_prior_drift")
        || msg.contains("project_already_configured")
        || msg.contains("rollback_release_unverified")
    {
        (StatusCode::CONFLICT, "operation_conflict")
    } else if msg.contains("not_found") {
        (StatusCode::NOT_FOUND, "not_found")
    } else {
        (StatusCode::BAD_REQUEST, "profile_write_failed")
    };
    error_response(status, code, "Could not save P10 profile")
}

async fn check_put_replay(
    store: &Store,
    owner: &str,
    actor: &str,
    kind: P10ProfileKind,
    slug: &str,
    body: &PutProfileRequest,
) -> Option<Response> {
    let existing = store
        .p10_get_management_profile_by_operation(owner, &body.operation_id)
        .await
        .ok()
        .flatten()?;
    let mut sorted_req_deps = body.dependencies.clone();
    sorted_req_deps.sort();
    let mut existing_dep_refs: Vec<String> = existing
        .dependencies
        .iter()
        .map(P10ProfileDependency::portolan_ref)
        .collect();
    existing_dep_refs.sort();
    let canonical_fields = canonical(&body.fields);
    if existing.kind == kind
        && existing.slug == slug
        && !existing.archived
        && existing.actor_id == actor
        && existing.payload_json == canonical_fields
        && existing_dep_refs == sorted_req_deps
    {
        Some(no_store_json(
            StatusCode::OK,
            &json!({
                "status": "committed",
                "replayed": true,
                "profile": profile_view(&existing),
            }),
        ))
    } else {
        Some(error_response(
            StatusCode::CONFLICT,
            "operation_reused",
            "Operation ID was already committed with different parameters",
        ))
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_put_write(
    state: &Arc<AppState>,
    store: &Store,
    auth: &AuthenticatedProductRequest,
    challenges: &preferences::Challenges,
    peer: Option<std::net::SocketAddr>,
    staged: &StagedP10Plan,
    req: &PutP10ManagementProfile,
    step_up: Option<&preferences::step_up::StepUp>,
) -> Response {
    let outcome = if req.privileged {
        let verified = match authorize_p10_step_up(
            state,
            auth,
            challenges,
            peer,
            staged.base,
            &staged.plan.digest,
            step_up,
        )
        .await
        {
            Ok(StepUpResult::Challenge(resp)) => return resp,
            Ok(StepUpResult::Verified(req)) => *req,
            Err(resp) => return *resp,
        };
        let Some(session) = auth.cookie_session.as_ref() else {
            return error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Interactive Cardea session required",
            );
        };
        let Some(expires_ms) = verified.proof_expires_ms else {
            return error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Verified step-up expiry missing",
            );
        };
        let commit = BlueprintCommit {
            confirmation: Some(Confirmation {
                owner: auth.principal.user_id.as_str(),
                digest: &staged.plan.digest,
                session,
                expires_ms,
            }),
            base: staged.base,
            digest: &staged.plan.digest,
        };
        authorized(
            verified,
            store.p10_put_management_profile(req, Some(commit)),
        )
        .await
    } else {
        store.p10_put_management_profile(req, None).await
    };
    match outcome {
        Ok(P10ProfileWriteOutcome::Applied(rec)) => no_store_json(
            StatusCode::OK,
            &json!({
                "status": "committed",
                "replayed": false,
                "plan_digest": staged.plan.digest,
                "base": staged.base,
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
                "base": staged.base,
                "requires_step_up": staged.plan.requires_step_up,
                "profile": profile_view(&rec),
            }),
        ),
        Ok(P10ProfileWriteOutcome::Conflict { current_revision }) => error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            format!("Profile revision conflict (current={current_revision})"),
        ),
        Err(error) => map_store_write_error(error),
    }
}

pub(in crate::server) async fn api_put_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Extension(challenges): Extension<Arc<preferences::Challenges>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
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
    let actor = actor_id_for(auth);

    // Check idempotent replay BEFORE expected_revision/base/plan checks.
    if let Some(resp) = check_put_replay(store, owner, &actor, kind, &slug, &body).await {
        return resp;
    }

    match environment_refusal(store, owner, kind, &slug, &body.fields).await {
        Ok(None) => {}
        Ok(Some(refusal)) => {
            let status = if refusal["error"] == "invalid_environment" {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::CONFLICT
            };
            let code = refusal["error"].clone();
            let mut error = refusal;
            error["code"] = code;
            return no_store_json(status, &json!({ "error": error }));
        }
        Err(code) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                code,
                "Could not check the project environment",
            );
        }
    }

    let staged = match build_p10_plan(
        store,
        owner,
        auth.is_person(),
        kind,
        &slug,
        &body.fields,
        &body.dependencies,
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
            "Plan digest no longer matches live state, ceilings, or dependencies",
        );
    }
    let payload_json = canonical(&body.fields);
    let Ok(payload_digest) =
        compute_profile_payload_digest(&payload_json, &staged.resolved_dependencies)
    else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile",
            "Invalid profile payload or dependencies",
        );
    };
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
        dependencies: staged.resolved_dependencies.clone(),
        payload_digest,
        archived: false,
        actor_id: actor,
        operation_id: body.operation_id.clone(),
        agent_session,
        portolan_base: body.base.or(Some(staged.base)),
        portolan_digest: Some(staged.plan.digest.clone()),
        // A page that promises a passkey gets one, also for a change that could
        // do without.
        privileged: staged.plan.requires_step_up || body.step_up.is_some(),
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    execute_put_write(
        &state,
        store,
        auth,
        &challenges,
        peer.map(|Extension(axum::extract::ConnectInfo(addr))| addr),
        &staged,
        &req,
        body.step_up.as_ref(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_archive_write(
    state: &Arc<AppState>,
    store: &Store,
    auth: &AuthenticatedProductRequest,
    challenges: &preferences::Challenges,
    peer: Option<std::net::SocketAddr>,
    current: P10ManagementProfileRecord,
    body: ArchiveProfileRequest,
    actor: String,
    plan: PortolanPlan,
    base: i64,
) -> Response {
    let owner = auth.principal.user_id.as_str();
    let verified = match authorize_p10_step_up(
        state,
        auth,
        challenges,
        peer,
        base,
        &plan.digest,
        body.step_up.as_ref(),
    )
    .await
    {
        Ok(StepUpResult::Challenge(resp)) => return resp,
        Ok(StepUpResult::Verified(req)) => *req,
        Err(resp) => return *resp,
    };
    let Some(session) = auth.cookie_session.as_ref() else {
        return error_response(
            StatusCode::PRECONDITION_REQUIRED,
            "cardea_step_up_required",
            "Interactive Cardea session required",
        );
    };
    let Some(expires_ms) = verified.proof_expires_ms else {
        return error_response(
            StatusCode::PRECONDITION_REQUIRED,
            "cardea_step_up_required",
            "Verified step-up expiry missing",
        );
    };
    let req = PutP10ManagementProfile {
        owner_user_id: owner.to_owned(),
        kind: current.kind,
        slug: current.slug,
        expected_revision: body.expected_revision,
        payload_json: current.payload_json,
        dependencies: current.dependencies,
        payload_digest: current.payload_digest,
        archived: true,
        actor_id: actor,
        operation_id: body.operation_id,
        agent_session: None,
        portolan_base: Some(base),
        portolan_digest: Some(plan.digest.clone()),
        privileged: true,
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    let commit = BlueprintCommit {
        confirmation: Some(Confirmation {
            owner,
            digest: &plan.digest,
            session,
            expires_ms,
        }),
        base,
        digest: &plan.digest,
    };
    match authorized(
        verified,
        store.p10_put_management_profile(&req, Some(commit)),
    )
    .await
    {
        Ok(P10ProfileWriteOutcome::Applied(rec)) => no_store_json(
            StatusCode::OK,
            &json!({
                "status": "archived",
                "replayed": false,
                "plan_digest": plan.digest,
                "base": base,
                "profile": profile_view(&rec),
            }),
        ),
        Ok(P10ProfileWriteOutcome::Replayed(rec)) => no_store_json(
            StatusCode::OK,
            &json!({
                "status": "archived",
                "replayed": true,
                "plan_digest": plan.digest,
                "base": base,
                "profile": profile_view(&rec),
            }),
        ),
        Ok(P10ProfileWriteOutcome::Conflict { .. }) => error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            "Profile revision conflict",
        ),
        Err(error) => map_store_write_error(error),
    }
}

pub(in crate::server) async fn api_archive_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Extension(challenges): Extension<Arc<preferences::Challenges>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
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
    let actor = actor_id_for(auth);
    if let Ok(Some(existing)) = store
        .p10_get_management_profile_by_operation(owner, &body.operation_id)
        .await
    {
        if existing.kind == kind
            && existing.slug == slug
            && existing.archived
            && existing.actor_id == actor
        {
            return no_store_json(
                StatusCode::OK,
                &json!({
                    "status": "archived",
                    "replayed": true,
                    "profile": profile_view(&existing),
                }),
            );
        }
        return error_response(
            StatusCode::CONFLICT,
            "operation_reused",
            "Operation ID was already committed with different parameters",
        );
    }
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
    if current.archived {
        return error_response(
            StatusCode::CONFLICT,
            "already_archived",
            "Profile is already archived",
        );
    }
    if current.revision != body.expected_revision {
        return error_response(
            StatusCode::CONFLICT,
            "revision_conflict",
            "Expected revision does not match current head",
        );
    }
    if store
        .p10_profile_has_active_references(owner, kind, &slug)
        .await
        .unwrap_or(true)
    {
        return error_response(
            StatusCode::CONFLICT,
            "profile_in_use",
            "Cannot archive a profile referenced by active bindings or dependent profiles",
        );
    }
    let (plan, base) = match build_p10_archive_plan(store, owner, &current).await {
        Ok(res) => res,
        Err(code) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Could not classify archive plan",
            );
        }
    };
    if let Some(expected_base) = body.base
        && expected_base != base
    {
        return error_response(
            StatusCode::CONFLICT,
            "stale_base",
            "Portolan base revision changed before archive",
        );
    }
    if let Some(ref approved) = body.plan_digest
        && approved != &plan.digest
    {
        return error_response(
            StatusCode::CONFLICT,
            "plan_drift_conflict",
            "Archive plan digest no longer matches live state",
        );
    }
    execute_archive_write(
        &state,
        store,
        auth,
        &challenges,
        peer.map(|Extension(axum::extract::ConnectInfo(addr))| addr),
        current,
        body,
        actor,
        plan,
        base,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_bind_write(
    state: &Arc<AppState>,
    store: &Store,
    auth: &AuthenticatedProductRequest,
    challenges: &preferences::Challenges,
    peer: Option<std::net::SocketAddr>,
    req: &NewP10ProfileBinding,
    base: i64,
    bind_digest: &str,
    step_up: Option<&preferences::step_up::StepUp>,
) -> Response {
    let owner = auth.principal.user_id.as_str();
    let result = if req.privileged {
        let verified =
            match authorize_p10_step_up(state, auth, challenges, peer, base, bind_digest, step_up)
                .await
            {
                Ok(StepUpResult::Challenge(resp)) => return resp,
                Ok(StepUpResult::Verified(v)) => *v,
                Err(resp) => return *resp,
            };
        let Some(session) = auth.cookie_session.as_ref() else {
            return error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Interactive Cardea session required",
            );
        };
        let Some(expires_ms) = verified.proof_expires_ms else {
            return error_response(
                StatusCode::PRECONDITION_REQUIRED,
                "cardea_step_up_required",
                "Verified step-up expiry missing",
            );
        };
        let commit = BlueprintCommit {
            confirmation: Some(Confirmation {
                owner,
                digest: bind_digest,
                session,
                expires_ms,
            }),
            base,
            digest: bind_digest,
        };
        authorized(verified, store.p10_bind_profile_revision(req, Some(commit))).await
    } else {
        store.p10_bind_profile_revision(req, None).await
    };
    match result {
        Ok(binding) => no_store_json(
            StatusCode::CREATED,
            &json!({
                "binding": binding,
                "plan_digest": bind_digest,
                "base": base,
                "requires_step_up": req.privileged,
            }),
        ),
        Err(error) => map_store_write_error(error),
    }
}

async fn load_bind_comparison(
    store: &Store,
    owner: &str,
    kind: P10ProfileKind,
    slug: &str,
    body: &BindProfileRequest,
) -> Result<
    (
        Option<String>,
        bool,
        i64,
        crate::store::p10_management::P10AuthoritativeCeilings,
    ),
    Box<Response>,
> {
    let Some(candidate) = store
        .p10_get_management_profile(owner, kind, slug, Some(body.profile_revision))
        .await
        .ok()
        .flatten()
    else {
        return Err(Box::new(error_response(
            StatusCode::NOT_FOUND,
            "profile_revision_not_found",
            "Profile revision not found",
        )));
    };
    if candidate.archived || candidate.payload_digest != body.payload_digest {
        return Err(Box::new(error_response(
            StatusCode::CONFLICT,
            "profile_binding_mismatch",
            "Profile revision is archived or digest does not match",
        )));
    }
    let head = match store
        .p10_get_management_profile(owner, kind, slug, None)
        .await
    {
        Ok(Some(head)) => head,
        Ok(None) => {
            return Err(Box::new(error_response(
                StatusCode::NOT_FOUND,
                "profile_revision_not_found",
                "Profile head revision not found",
            )));
        }
        Err(error) => {
            tracing::warn!(%error, "failed to load profile head revision for bind");
            return Err(Box::new(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "profile_read_failed",
                "Could not verify profile head revision",
            )));
        }
    };
    if head.archived {
        return Err(Box::new(error_response(
            StatusCode::CONFLICT,
            "profile_archived",
            "Cannot bind an older revision of an archived profile",
        )));
    }
    let Ok(ceilings) = store.p10_authoritative_ceilings(owner).await else {
        return Err(Box::new(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ceiling_unavailable",
            "Authoritative ceilings unavailable",
        )));
    };
    let base = store.p10_portolan_watermark().await.unwrap_or(0);
    if let Some(expected_base) = body.base
        && expected_base != base
    {
        return Err(Box::new(error_response(
            StatusCode::CONFLICT,
            "stale_base",
            "Portolan base revision changed before bind",
        )));
    }
    let prior_binding = store
        .p10_latest_profile_binding_before(
            owner,
            body.target_kind,
            &body.target_id,
            body.target_revision,
            kind,
        )
        .await
        .ok()
        .flatten();
    let prior_val: Option<Value> = if let Some(ref prior) = prior_binding {
        store
            .p10_get_management_profile(
                owner,
                prior.profile_kind,
                &prior.profile_slug,
                Some(prior.profile_revision),
            )
            .await
            .ok()
            .flatten()
            .and_then(|p| serde_json::from_str(&p.payload_json).ok())
    } else {
        None
    };
    let Ok(candidate_val) = serde_json::from_str::<Value>(&candidate.payload_json) else {
        return Err(Box::new(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_profile",
            "Stored profile payload invalid",
        )));
    };
    let narrowing = match is_p10_binding_strictly_narrowing(
        kind,
        prior_val.as_ref(),
        &candidate_val,
        &ceilings,
    ) {
        Ok(n) => n,
        Err(err) => {
            return Err(Box::new(error_response(
                StatusCode::FORBIDDEN,
                compiler_error_code(err),
                "Binding candidate violates authoritative ceilings",
            )));
        }
    };
    Ok((
        prior_binding.map(|p| p.payload_digest),
        narrowing,
        base,
        ceilings,
    ))
}

pub(in crate::server) async fn api_bind_profile(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Extension(challenges): Extension<Arc<preferences::Challenges>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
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
    let owner = auth.principal.user_id.as_str();
    let (expected_prior_digest, narrowing, base, ceilings) =
        match load_bind_comparison(store, owner, kind, &slug, &body).await {
            Ok(v) => v,
            Err(resp) => return *resp,
        };
    let requires_step_up = !narrowing;
    let bind_digest = hex_sha256(
        canonical(&json!([
            "p10_bind",
            owner,
            base,
            body.target_kind,
            body.target_id,
            body.target_revision,
            kind,
            slug,
            body.profile_revision,
            body.payload_digest,
            ceilings.host_revision,
            ceilings.owner_revision,
            ceilings.user_revision,
        ]))
        .as_bytes(),
    );
    let agent_session = match &auth.caller {
        crate::prompt_origin::RequestCaller::Agent { session_id } => Some(session_id.clone()),
        _ => None,
    };
    let req = NewP10ProfileBinding {
        owner_user_id: owner.to_owned(),
        target_kind: body.target_kind,
        target_id: body.target_id,
        target_revision: body.target_revision,
        profile_kind: kind,
        profile_slug: slug,
        profile_revision: body.profile_revision,
        payload_digest: body.payload_digest,
        operation_id: body.operation_id,
        agent_session,
        privileged: requires_step_up,
        portolan_base: Some(base),
        portolan_digest: Some(bind_digest.clone()),
        expected_prior_digest,
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    execute_bind_write(
        &state,
        store,
        auth,
        &challenges,
        peer.map(|Extension(axum::extract::ConnectInfo(addr))| addr),
        &req,
        base,
        &bind_digest,
        body.step_up.as_ref(),
    )
    .await
}
