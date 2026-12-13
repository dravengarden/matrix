//! Operator-only pull protocol. The scheduler owns the durable lease and fences
//! attempts. A Controller restart drops the handles, so workers stop at expiry.
use super::AuthenticatedProductRequest;
use crate::store::{
    Store,
    ci::{CiSchedulerStore, storage_failure},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::post,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

type Error = (StatusCode, &'static str);
type Reply = Result<Json<Value>, Error>;
type Auth = Extension<AuthenticatedProductRequest>;
type Db = Option<Store>;
const BAD: Error = (StatusCode::BAD_REQUEST, "invalid CI worker input");
const STALE: Error = (StatusCode::CONFLICT, "CI operation conflicted");
const DOWN: Error = (StatusCode::SERVICE_UNAVAILABLE, "scheduler unavailable");

fn failure(err: anyhow::Error) -> Error {
    if storage_failure(&err) {
        tracing::warn!(%err,"CI storage error");
        DOWN
    } else {
        STALE
    }
}

fn scheduler<'a>(
    db: &'a Db,
    auth: &AuthenticatedProductRequest,
) -> Result<&'a CiSchedulerStore, Error> {
    if !auth.principal.can_reorder() {
        return Err((StatusCode::FORBIDDEN, "operator required"));
    }
    db.as_ref()
        .ok_or(DOWN)?
        .ci_scheduler_store()
        .map_err(|err| {
            tracing::warn!(%err, "CI scheduler unavailable");
            DOWN
        })
}

fn id(s: &str) -> Result<(), Error> {
    if s.is_empty()
        || s.len() > 128
        || matches!(s, "." | "..")
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(BAD);
    }
    Ok(())
}

// The scheduler's input structs are exposed through its methods only. Check
// the decoded keys too, as the storage types tolerate extra persisted fields.
fn strict<T: DeserializeOwned + Serialize>(value: Value) -> Result<T, Error> {
    let decoded: T = serde_json::from_value(value.clone()).map_err(|err| {
        tracing::debug!(category = ?err.classify(), "invalid scheduler request");
        BAD
    })?;
    let fields = serde_json::to_value(&decoded).map_err(|err| {
        tracing::error!(%err, "scheduler input serialization failed");
        DOWN
    })?;
    if !value
        .as_object()
        .ok_or(BAD)?
        .keys()
        .all(|k| fields.get(k).is_some())
    {
        return Err(BAD);
    }
    Ok(decoded)
}

pub(super) fn routes() -> Router<Db> {
    Router::new()
        .route("/api/ci/workers/register", post(register))
        .route("/api/ci/jobs", post(enqueue))
        .route("/api/ci/jobs/claim", post(claim))
        .route("/api/ci/jobs/{job_id}/renew", post(renew))
        .route("/api/ci/jobs/{job_id}/complete", post(complete))
        .layer(Extension(Handles::default()))
        .layer(DefaultBodyLimit::max(65536))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    registration: Value,
    policy: Option<Value>,
}
async fn register(State(db): State<Db>, Extension(auth): Auth, Json(r): Json<Register>) -> Reply {
    let store = scheduler(&db, &auth)?;
    for key in ["worker_id", "host_id", "arch"] {
        id(r.registration[key].as_str().ok_or(BAD)?)?;
    }
    if r.registration["runtime_only"] != false {
        return Err(BAD);
    }
    let policy = r.policy.map(strict).transpose()?.unwrap_or_default();
    store
        .register_worker(&strict(r.registration)?, policy)
        .await
        .map_err(failure)?;
    Ok(Json(json!({"registered":true})))
}

async fn enqueue(State(db): State<Db>, Extension(auth): Auth, Json(j): Json<Value>) -> Reply {
    let store = scheduler(&db, &auth)?;
    for key in ["job_id", "repo", "required_arch"] {
        id(j[key].as_str().ok_or(BAD)?)?;
    }
    if let Some(parent) = j["speculation_parent_job_id"].as_str() {
        id(parent)?;
    }
    let oid = j["candidate_oid"].as_str().ok_or(BAD)?;
    if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BAD);
    }
    store.enqueue_job(&strict(j)?).await.map_err(failure)?;
    Ok(Json(json!({"queued":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    worker_id: String,
    telemetry: Value,
    ttl_ms: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Renew {
    worker_id: String,
    lease_token: Option<String>,
    ttl_ms: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Complete {
    worker_id: String,
    lease_token: Option<String>,
    passed: bool,
    reason_code: Option<String>,
    evidence_sha256: Option<String>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn ttl(ms: Option<i64>) -> i64 {
    ms.unwrap_or(60000).clamp(5000, 300000)
}

enum Update {
    Renew(i64),
    Complete(Complete),
}
struct Request {
    update: Update,
    reply: oneshot::Sender<Reply>,
}
struct Handle {
    worker: String,
    token: String,
    tx: mpsc::Sender<Request>,
}
type Handles = Arc<Mutex<HashMap<String, Handle>>>;

async fn claim(
    State(db): State<Db>,
    Extension(auth): Auth,
    Extension(handles): Extension<Handles>,
    Json(c): Json<Claim>,
) -> Reply {
    let store = scheduler(&db, &auth)?.clone();
    id(&c.worker_id)?;
    let telemetry = strict(c.telemetry)?;
    store.expire_stale_leases(now()).await.map_err(failure)?;
    let Some(mut lease) = store
        .claim_next_job(&c.worker_id, telemetry, now(), ttl(c.ttl_ms))
        .await
        .map_err(failure)?
    else {
        return Ok(Json(
            json!({"claimed":false,"lease":null,"reason":"empty_or_insufficient_capacity"}),
        ));
    };
    let token = uuid::Uuid::new_v4().to_string();
    let response = json!({"claimed":true,"lease":{"job":lease.job(),"nix_cores":lease.nix_cores,"lease_token":token}});
    let (tx, mut rx) = mpsc::channel::<Request>(4);
    {
        let mut map = handles.lock();
        map.retain(|_, h| !h.tx.is_closed());
        map.insert(
            lease.job().job_id.clone(),
            Handle {
                worker: c.worker_id,
                token,
                tx,
            },
        );
    }
    // Keep the opaque attempt handle intact and serialize updates for this job.
    tokio::spawn(async move {
        loop {
            let remaining = lease
                .job()
                .lease_expires_at_ms
                .unwrap_or_default()
                .saturating_sub(now());
            if remaining <= 0 {
                break;
            }
            let Ok(Some(req)) =
                tokio::time::timeout(Duration::from_millis(remaining as u64), rx.recv()).await
            else {
                break;
            };
            let result = match req.update {
                Update::Renew(ms) => store
                    .renew_lease(&mut lease, now(), ms)
                    .await
                    .map_err(failure)
                    .map(|()| Json(json!({"lease_expires_at_ms":lease.job().lease_expires_at_ms}))),
                Update::Complete(done) => {
                    let reason = if done.passed {
                        None
                    } else {
                        let code = done.reason_code.as_deref().unwrap_or("GateFailed");
                        let Ok(reason) = serde_json::from_value(json!(code)) else {
                            let _ = req.reply.send(Err(BAD));
                            continue;
                        };
                        Some(reason)
                    };
                    // complete_job cancels descendants in the same transaction.
                    if let Err(err) = store.complete_job(&lease, now(), reason).await {
                        Err(failure(err))
                    } else {
                        tracing::info!(job_id=%lease.job().job_id,passed=done.passed,evidence_sha256=?done.evidence_sha256,"CI job completed");
                        let _ = req.reply.send(Ok(Json(json!({"completed":true}))));
                        break;
                    }
                }
            };
            let _ = req.reply.send(result);
        }
    });
    Ok(Json(response))
}

async fn update(
    handles: Handles,
    job: String,
    worker: &str,
    token: Option<&str>,
    update: Update,
) -> Reply {
    id(&job)?;
    id(worker)?;
    let tx = {
        let map = handles.lock();
        let h = map.get(&job).ok_or(STALE)?;
        if h.worker != worker || token.is_some_and(|t| t != h.token) {
            return Err(STALE);
        }
        h.tx.clone()
    };
    let (reply, rx) = oneshot::channel();
    tx.try_send(Request { update, reply })
        .map_err(|err| match err {
            mpsc::error::TrySendError::Closed(_) => STALE,
            mpsc::error::TrySendError::Full(_) => {
                (StatusCode::TOO_MANY_REQUESTS, "lease update pending")
            }
        })?;
    rx.await.map_err(|err| {
        tracing::debug!(%job, %err, "lease update channel closed");
        STALE
    })?
}

async fn renew(
    State(db): State<Db>,
    Extension(auth): Auth,
    Extension(handles): Extension<Handles>,
    Path(job): Path<String>,
    Json(r): Json<Renew>,
) -> Reply {
    scheduler(&db, &auth)?;
    update(
        handles,
        job,
        &r.worker_id,
        r.lease_token.as_deref(),
        Update::Renew(ttl(r.ttl_ms)),
    )
    .await
}
async fn complete(
    State(db): State<Db>,
    Extension(auth): Auth,
    Extension(handles): Extension<Handles>,
    Path(job): Path<String>,
    Json(mut c): Json<Complete>,
) -> Reply {
    scheduler(&db, &auth)?;
    if (c.passed && c.reason_code.is_some())
        || c.evidence_sha256
            .as_ref()
            .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(BAD);
    }
    let worker = std::mem::take(&mut c.worker_id);
    let token = c.lease_token.take();
    update(handles, job, &worker, token.as_deref(), Update::Complete(c)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{admin::AdminRole, product_auth::ProductPrincipal, prompt_origin::RequestCaller};
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    async fn call(app: &Router, path: &str, value: Value, role: AdminRole, status: u16) -> Value {
        let auth = AuthenticatedProductRequest {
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
        let request = Request::post(path)
            .header("content-type", "application/json")
            .extension(auth)
            .body(Body::from(value.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let actual = response.status();
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        assert_eq!(actual, status, "{path}: {bytes:?}");
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    #[tokio::test]
    async fn ci_worker_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", tmp.path().join("ci.db").display());
        let db = Store::connect(&url, tmp.path().into()).await.unwrap();
        db.migrate().await.unwrap();
        let app = routes().with_state(Some(db.clone()));
        let post = async |path: &str, value: Value, status: u16| {
            call(&app, path, value, AdminRole::Operator, status).await
        };
        let register = "/api/ci/workers/register";
        let jobs = "/api/ci/jobs";
        let claim = "/api/ci/jobs/claim";
        let renew = "/api/ci/jobs/a/renew";
        let complete = "/api/ci/jobs/a/complete";
        let mut reg = json!({"registration":{"worker_id":"w","host_id":"hawk","arch":"linux","capabilities":[],"max_nix_jobs":2,"max_nix_cores":4,"runtime_only":false}});
        let job = json!({"job_id":"a","repo":"demo","candidate_oid":"a".repeat(40),"target_branch":"main","kind":"gate_slice","required_arch":"linux","required_capabilities":[],"weight":"heavy","priority":1,"state":"queued"});
        let mut request = json!({"worker_id":"w","telemetry":{"cpu_free_ratio":0.1,"mem_available_gib":60.0,"io_psi_avg10":0.0,"observed_at_ms":now()},"ttl_ms":1});
        for (path, body) in [
            (register, reg.clone()),
            (jobs, job.clone()),
            (claim, request.clone()),
            (renew, json!({"worker_id":"w"})),
            (complete, json!({"worker_id":"w","passed":false})),
        ] {
            call(&app, path, body, AdminRole::Viewer, 403).await;
        }
        reg["registration"]["runtime_only"] = json!(true);
        post(register, reg.clone(), 400).await;
        reg["registration"]["runtime_only"] = json!(false);
        post(register, reg, 200).await;
        let mut bad = job.clone();
        bad["extra"] = json!(1);
        post(jobs, bad, 400).await;
        post(jobs, json!({"payload":"x".repeat(65536)}), 413).await;
        let mut child = job.clone();
        child["job_id"] = json!("b");
        child["speculation_parent_job_id"] = json!("a");
        post(jobs, job, 200).await;
        post(jobs, child, 200).await;
        let deferred = post(claim, request.clone(), 200).await;
        assert_eq!(deferred["claimed"], false);
        assert!(deferred["lease"].is_null());
        request["telemetry"]["cpu_free_ratio"] = json!(0.8);
        let before = now();
        let lease = post(claim, request.clone(), 200).await;
        assert_eq!(lease["lease"]["job"]["job_id"], "a");
        assert!(
            lease["lease"]["job"]["lease_expires_at_ms"]
                .as_i64()
                .unwrap()
                >= before + 5000
        );
        let token = &lease["lease"]["lease_token"];
        post(renew, json!({"worker_id":"other"}), 409).await;
        post(renew, json!({"worker_id":"w","lease_token":"stale"}), 409).await;
        let renewed = post(
            renew,
            json!({"worker_id":"w","lease_token":token,"ttl_ms":400000}),
            200,
        )
        .await;
        assert!(renewed["lease_expires_at_ms"].as_i64().unwrap() <= now() + 300000);
        post(
            complete,
            json!({"worker_id":"w","passed":false,"evidence_sha256":"b".repeat(64)}),
            200,
        )
        .await;
        let store = db.ci_scheduler_store().unwrap();
        assert_eq!(json!(store.job("a").await.unwrap().state), "failed");
        assert_eq!(
            json!(store.job("b").await.unwrap().state),
            "cancelled_superseded"
        );
        assert_eq!(post(claim, request, 200).await["claimed"], false);
    }
}
