//! HTTP and control share typed handlers, request limits and product principals.
use super::AuthenticatedProductRequest;
use crate::prompt_origin::RequestCaller;
use crate::store::{Store, ci::*};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::StatusCode,
    routing::{MethodRouter, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

type Db = Option<Store>;
type Auth = Extension<AuthenticatedProductRequest>;
type Error = (StatusCode, &'static str);
type Reply = Result<Json<Value>, Error>;
const BAD: Error = (StatusCode::BAD_REQUEST, "invalid CI input");
const DENIED: Error = (StatusCode::FORBIDDEN, "permission denied");
const UNAVAILABLE: Error = (StatusCode::SERVICE_UNAVAILABLE, "CI store unavailable");

pub(crate) fn adapter(name: &str) -> Option<(&'static str, &'static str, MethodRouter<Db>)> {
    Some(match name {
        "ci.fleet_state" => ("GET", "/api/ci/fleet/state", get(fleet)),
        "ci.change_submit" => ("POST", "/api/ci/changes", post(submit)),
        "ci.change_revise" => ("POST", "/api/ci/changes/{change_id}/revise", post(revise)),
        "ci.change_withdraw" => (
            "POST",
            "/api/ci/changes/{change_id}/withdraw",
            post(withdraw),
        ),
        "ci.bundle_submit" => ("POST", "/api/ci/bundles", post(bundle)),
        _ => return None,
    })
}

pub fn routes() -> Router<Db> {
    let mut router = Router::new()
        .route("/api/ci/changes", get(list))
        .route("/api/ci/changes/{change_id}/approve", post(approve))
        .route("/api/ci/changes/{change_id}", get(status));
    for name in [
        "ci.fleet_state",
        "ci.change_submit",
        "ci.change_revise",
        "ci.change_withdraw",
        "ci.bundle_submit",
    ] {
        let (_, path, handler) = adapter(name).unwrap();
        router = router.route(path, handler);
    }
    router.layer(DefaultBodyLimit::max(65536))
}

fn writer(db: &Db, auth: &AuthenticatedProductRequest) -> Result<(), Error> {
    if !auth.principal.can_reorder() {
        return Err(DENIED);
    }
    if db.is_none() {
        return Err(UNAVAILABLE);
    }
    Ok(())
}
fn registry(db: &Db) -> Result<&ChangeStore, Error> {
    db.as_ref()
        .ok_or(UNAVAILABLE)?
        .change_store()
        .map_err(unavailable)
}
fn unavailable(error: anyhow::Error) -> Error {
    tracing::warn!(%error,"CI store unavailable");
    UNAVAILABLE
}
fn failure(err: anyhow::Error) -> Error {
    if crate::store::ci::storage_failure(&err) {
        return unavailable(err);
    }
    match err.downcast_ref::<BundleError>() {
        Some(BundleError::MissingChange(_)) => (StatusCode::NOT_FOUND, "change not found"),
        Some(_) => (StatusCode::BAD_REQUEST, "invalid atomic bundle"),
        None => (StatusCode::CONFLICT, "CI operation conflicted"),
    }
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn valid_text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 512 && !s.contains('\0')
}
fn valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submit {
    change_id: Option<String>,
    repo: String,
    target_branch: Option<String>,
    intent: String,
    revision_oid: String,
    #[serde(default)]
    depends_on: Vec<String>,
    vasco_spec: Option<String>,
    risk_tier: Option<String>,
    owner_session_id: Option<String>,
}
async fn submit(State(db): State<Db>, Extension(auth): Auth, Json(input): Json<Submit>) -> Reply {
    writer(&db, &auth)?;
    let store = registry(&db)?;
    let id = input.change_id.unwrap_or_else(new_change_id);
    let branch = input.target_branch.unwrap_or_else(|| "main".into());
    let mut owner = input.owner_session_id;
    if let RequestCaller::Agent { session_id } = auth.caller {
        if owner.as_ref().is_some_and(|s| s != &session_id) {
            return Err(DENIED);
        }
        owner = Some(session_id);
    }
    if !valid_id(&id)
        || !valid_text(&branch)
        || !valid_text(&input.repo)
        || input.intent.trim().is_empty()
        || input.intent.len() > 4096
        || !valid_oid(&input.revision_oid)
        || input.depends_on.len() > 128
        || input.depends_on.iter().any(|d| !valid_id(d) || d == &id)
        || owner.as_deref().is_some_and(|s| !valid_id(s))
        || input.vasco_spec.as_deref().is_some_and(|s| !valid_text(s))
    {
        return Err(BAD);
    }
    let risk_tier = match input
        .risk_tier
        .as_deref()
        .unwrap_or("routine")
        .to_ascii_lowercase()
        .as_str()
    {
        "routine" => RiskTier::Routine,
        "high" => RiskTier::High,
        "critical" => RiskTier::Critical,
        _ => return Err(BAD),
    };
    let change = ChangeRecord {
        change_id: id.clone(),
        repo: input.repo,
        target_branch: branch,
        intent: input.intent,
        current_revision: 1,
        revision_oid: input.revision_oid,
        depends_on: input.depends_on,
        vasco_spec: input.vasco_spec,
        risk_tier,
        approved: false,
        state: ChangeState::Draft,
        owner_session_id: owner,
    };
    store.submit_change(&change).await.map_err(failure)?;
    Ok(Json(json!(store.get_change(&id).await.map_err(failure)?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revise {
    revision_oid: String,
}
async fn revise(
    State(db): State<Db>,
    Extension(auth): Auth,
    Path(id): Path<String>,
    Json(input): Json<Revise>,
) -> Reply {
    writer(&db, &auth)?;
    if !valid_id(&id) || !valid_oid(&input.revision_oid) {
        return Err(BAD);
    }
    Ok(Json(json!(
        db.ok_or(UNAVAILABLE)?
            .ci_revise(&id, input.revision_oid)
            .await
            .map_err(failure)?
    )))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approve {
    revision: u32,
}
async fn approve(
    State(db): State<Db>,
    Extension(auth): Auth,
    Path(id): Path<String>,
    Json(input): Json<Approve>,
) -> Reply {
    writer(&db, &auth)?;
    if !valid_id(&id) || input.revision == 0 {
        return Err(BAD);
    }
    let store = registry(&db)?;
    store
        .mark_approved(&id, input.revision)
        .await
        .map_err(failure)?;
    Ok(Json(json!(store.get_change(&id).await.map_err(failure)?)))
}

async fn withdraw(State(db): State<Db>, Extension(auth): Auth, Path(id): Path<String>) -> Reply {
    writer(&db, &auth)?;
    Ok(Json(json!(
        db.ok_or(UNAVAILABLE)?
            .ci_withdraw(&id)
            .await
            .map_err(failure)?
    )))
}
async fn status(State(db): State<Db>, _: Auth, Path(id): Path<String>) -> Reply {
    Ok(Json(json!(
        registry(&db)?.get_change(&id).await.map_err(failure)?
    )))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    repo: Option<String>,
    state: Option<String>,
}
async fn list(State(db): State<Db>, _: Auth, Query(q): Query<Filter>) -> Reply {
    use ChangeState::*;
    let state = q
        .state
        .map(|s| {
            [
                Draft, Submitted, Holding, Queued, Testing, Integrated, Blocked, Withdrawn,
            ]
            .into_iter()
            .find(|v| format!("{v:?}").eq_ignore_ascii_case(&s))
            .ok_or(BAD)
        })
        .transpose()?;
    let changes = db
        .ok_or(UNAVAILABLE)?
        .list_changes(q.repo.as_deref(), state)
        .await
        .map_err(unavailable)?;
    Ok(Json(json!({"changes":changes,"limit":500})))
}
async fn bundle(
    State(db): State<Db>,
    Extension(auth): Auth,
    Json(mut b): Json<AtomicBundle>,
) -> Reply {
    writer(&db, &auth)?;
    if matches!(auth.caller,RequestCaller::Agent{session_id} if session_id!=b.planner_session_id) {
        return Err(DENIED);
    }
    if !valid_id(&b.bundle_id)
        || !valid_id(&b.planner_session_id)
        || !valid_text(&b.repo)
        || !valid_text(&b.target_branch)
        || b.change_ids.len() > 128
        || b.change_ids.iter().any(|id| !valid_id(id))
    {
        return Err(BAD);
    }
    b.change_ids = registry(&db)?.submit_bundle(&b).await.map_err(failure)?;
    Ok(Json(json!(b)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fleet {
    repo: Option<String>,
}
async fn fleet(State(db): State<Db>, _: Auth, Query(q): Query<Fleet>) -> Reply {
    Ok(Json(
        db.ok_or(UNAVAILABLE)?
            .fleet_state(q.repo.as_deref())
            .await
            .map_err(unavailable)?,
    ))
}

#[cfg(test)]
#[tokio::test]
async fn ci_approval_requires_operator_and_current_revision() -> anyhow::Result<()> {
    use crate::{admin::AdminRole, product_auth::ProductPrincipal};
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    let tmp = tempfile::tempdir()?;
    let url = format!("sqlite://{}", tmp.path().join("ci.db").display());
    let db = Store::connect(&url, tmp.path().into()).await?;
    db.migrate().await?;
    let auth = |role| AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: "op".into(),
            username: "op".into(),
            role,
        },
        caller: RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let app = routes().with_state(Some(db));
    let post = async |path: &str, role, body: Value| {
        app.clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("content-type", "application/json")
                    .extension(auth(role))
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    };
    let response = post("/api/ci/changes",AdminRole::Operator,
        json!({"change_id":"c1","repo":"demo","intent":"update","revision_oid":"a".repeat(40),"risk_tier":"high"})).await;
    assert_eq!(response.status(), StatusCode::OK);
    let path = "/api/ci/changes/c1/approve";
    assert_eq!(
        post(path, AdminRole::Viewer, json!({"revision":1}))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(path, AdminRole::Operator, json!({"revision":2}))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let response = post(path, AdminRole::Operator, json!({"revision":1})).await;
    assert_eq!(response.status(), StatusCode::OK);
    let change: ChangeRecord =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 65536).await?)?;
    assert!(change.approved);
    assert_eq!(change.state, ChangeState::Queued);
    Ok(())
}
