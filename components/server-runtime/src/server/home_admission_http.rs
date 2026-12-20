//! Opt-in Home ingress. The Controller installs neither extension by default.

use std::{path::Path, sync::Arc};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, rejection::JsonRejection},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use matrix_server_auth::netmap::{
    Netmap, NetmapFloorState, OwnerKeyPins, evaluate_cache_freshness,
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    actor_ledger::{RecoveryEvidence, Startup},
    home_admission::{
        AdmissionError, AdmissionOrigin, HomeAdmissionConfig, HomeAdmissionService, NetmapVerifier,
        SessionCreateRequest,
    },
};

#[cfg(test)]
mod tests;

/// Only verified transport middleware may insert this extension. Require a
/// direct local connection (never proxy loopback), or bind the presented key
/// to a current authorized netmap identity and generation on every request.
#[derive(Clone)]
pub enum VerifiedHomeAdmissionOrigin {
    LocalLoopback,
    RemotePeer {
        peer_node_id: String,
        presentation_generation: u64,
    },
}

impl VerifiedHomeAdmissionOrigin {
    fn borrowed(&self) -> AdmissionOrigin<'_> {
        match self {
            Self::LocalLoopback => AdmissionOrigin::LocalLoopback,
            Self::RemotePeer {
                peer_node_id,
                presentation_generation,
            } => AdmissionOrigin::RemotePeer {
                peer_node_id,
                presentation_generation: *presentation_generation,
            },
        }
    }
}

/// Required host bindings. All callbacks run on blocking threads.
pub trait HomeAdmissionHost: Send + Sync + 'static {
    /// Authenticate the complete Cardea payload, including sequence, deadline
    /// and removals, against trusted keys independent of the submitted map.
    fn verify_signature(&self, netmap: &Netmap, signature: &[u8]) -> bool;
    fn persist_floors(&self, floors: &NetmapFloorState) -> anyhow::Result<()>;
    /// Fence existing connections synchronously before the next admission.
    fn disconnect(&self, revoked: &[String]);
}

struct Snapshot {
    floors: NetmapFloorState,
    map: Option<Netmap>,
}

struct Home {
    service: HomeAdmissionService,
    home_id: String,
    daily_budget_cap_minor: i64,
    snapshot: Arc<Mutex<Snapshot>>,
    host: Arc<dyn HomeAdmissionHost>,
}

pub struct HomeAdmissionHttpService {
    home: Arc<tokio::sync::Mutex<Home>>,
}

impl HomeAdmissionHttpService {
    /// Call from blocking startup code with the durable anti-rollback floors.
    /// Remote admission stays fenced until a signed map is supplied.
    pub fn open_blocking(
        config: HomeAdmissionConfig,
        directory: &Path,
        startup: Startup,
        evidence: RecoveryEvidence<'_>,
        pins: OwnerKeyPins,
        floors: NetmapFloorState,
        host: Arc<dyn HomeAdmissionHost>,
    ) -> Result<Self, AdmissionError> {
        let snapshot = Arc::new(Mutex::new(Snapshot {
            floors: floors.clone(),
            map: None,
        }));
        // Observe the verifier's actual floor writes, including clock advances
        // during admission. A failed write invalidates its cache and ours.
        let view = snapshot.clone();
        let storage = host.clone();
        let verifier = NetmapVerifier::new(pins, floors, move |next| {
            let result = storage.persist_floors(next);
            let mut view = view.lock();
            if result.is_ok() {
                view.floors.clone_from(next);
            } else {
                view.map = None;
            }
            result
        });
        let home_id = config.home_id.clone();
        let daily_budget_cap_minor = config.daily_budget_cap_minor;
        let service = HomeAdmissionService::open(config, directory, startup, evidence, verifier)?;
        Ok(Self {
            home: Arc::new(tokio::sync::Mutex::new(Home {
                service,
                home_id,
                daily_budget_cap_minor,
                snapshot,
                host,
            })),
        })
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/api/home-admission/v1/status", get(status))
        .route("/api/home-admission/v1/sessions", post(create))
        .route("/api/home-admission/v1/netmap/revocations", post(revoke))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

struct Ingress(Arc<HomeAdmissionHttpService>, VerifiedHomeAdmissionOrigin);

impl<S: Send + Sync + 'static> FromRequestParts<S> for Ingress {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let Ok(Some(Extension(service))) =
            Option::<Extension<Arc<HomeAdmissionHttpService>>>::from_request_parts(parts, state)
                .await
        else {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "home_admission_disabled",
            ));
        };
        let origin = parts
            .extensions
            .get::<VerifiedHomeAdmissionOrigin>()
            .cloned()
            .ok_or(ApiError(StatusCode::UNAUTHORIZED, "origin_required"))?;
        Ok(Self(service, origin))
    }
}

type Reply = Result<Response, ApiError>;

impl Ingress {
    async fn run(
        self,
        work: impl FnOnce(&mut Home, AdmissionOrigin<'_>, i64) -> Reply + Send + 'static,
    ) -> Reply {
        // Queue asynchronously so contending requests cannot occupy the whole
        // blocking pool. Keep the guard through commit even if HTTP is cancelled.
        let guard = self.0.home.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let mut home = guard;
            work(
                &mut home,
                self.1.borrowed(),
                chrono::Utc::now().timestamp_millis(),
            )
        })
        .await
        .map_err(|error| {
            tracing::error!(%error, "Home admission task failed");
            ApiError::UNAVAILABLE
        })?
    }
}

struct ApiError(StatusCode, &'static str);

impl ApiError {
    const INVALID: Self = Self(StatusCode::BAD_REQUEST, "invalid_request");
    const UNAVAILABLE: Self = Self(StatusCode::SERVICE_UNAVAILABLE, "home_unavailable");
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        reply(self.0, json!({"error": self.1}))
    }
}

impl From<JsonRejection> for ApiError {
    fn from(error: JsonRejection) -> Self {
        tracing::debug!(status = %error.status(), "Rejected Home admission body");
        Self::INVALID
    }
}

impl From<AdmissionError> for ApiError {
    fn from(error: AdmissionError) -> Self {
        use AdmissionError::*;
        match error {
            InvalidRequest | ClockSkewExceeded | Encoding(_) => Self::INVALID,
            NotSessionHome | PeerRevoked | PeerUnknown | PeerRoleDenied => {
                Self(StatusCode::FORBIDDEN, "forbidden")
            }
            IdempotencyConflict => Self(StatusCode::CONFLICT, "idempotency_conflict"),
            DailyBudgetExceeded => Self(StatusCode::TOO_MANY_REQUESTS, "daily_budget_exceeded"),
            RemoteAuthStale | HomeUnavailable { .. } | Ledger(_) => Self::UNAVAILABLE,
        }
    }
}

fn reply(status: StatusCode, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

async fn status(ingress: Ingress) -> Reply {
    ingress
        .run(|home, origin, now| {
            let view = home.snapshot.lock();
            let fresh = view.map.as_ref().is_some_and(|map| {
                evaluate_cache_freshness(&mut view.floors.clone(), map, now).remote_auth_allowed
            });
            if let AdmissionOrigin::RemotePeer {
                peer_node_id,
                presentation_generation,
            } = origin
            {
                if !fresh {
                    return Err(AdmissionError::RemoteAuthStale.into());
                }
                if view
                    .floors
                    .revoked_generations
                    .get(peer_node_id)
                    .is_some_and(|floor| presentation_generation <= *floor)
                {
                    return Err(AdmissionError::PeerRevoked.into());
                }
            }
            Ok(reply(
                StatusCode::OK,
                json!({
                    "home_id": home.home_id,
                    "role": "home",
                    "netmap_generation": view.floors.highest_seq,
                    "netmap_fresh": fresh,
                    "revoked_floors": view.floors.revoked_generations,
                    "daily_budget_cap_minor": home.daily_budget_cap_minor,
                }),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionCreatePayload {
    create_request_id: String,
    actor_id: String,
    workspace: String,
    day_key: String,
    budget_minor: i64,
    created_at_ms: i64,
}

async fn create(
    ingress: Ingress,
    body: Result<Json<SessionCreatePayload>, JsonRejection>,
) -> Reply {
    let Json(payload) = body?;
    ingress
        .run(move |home, origin, now| {
            let receipt = home.service.admit_session(
                &SessionCreateRequest {
                    create_request_id: &payload.create_request_id,
                    actor_id: &payload.actor_id,
                    workspace: &payload.workspace,
                    day_key: &payload.day_key,
                    budget_minor: payload.budget_minor,
                    created_at_ms: payload.created_at_ms,
                },
                origin,
                now,
            )?;
            let code = if receipt.replayed {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            Ok(reply(
                code,
                json!({
                    "home_id": receipt.home_id, "actor_id": receipt.actor_id,
                    "op_id": receipt.op_id, "receipt_id": receipt.receipt_id,
                    "revision": receipt.revision, "replayed": receipt.replayed,
                }),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedUpdate {
    netmap: Netmap,
    signature: Vec<u8>,
}

async fn revoke(ingress: Ingress, body: Result<Json<SignedUpdate>, JsonRejection>) -> Reply {
    if !matches!(ingress.1, VerifiedHomeAdmissionOrigin::LocalLoopback) {
        return Err(AdmissionError::PeerRoleDenied.into());
    }
    let Json(update) = body?;
    ingress
        .run(move |home, _, now| {
            if update.signature.is_empty()
                || !home
                    .host
                    .verify_signature(&update.netmap, &update.signature)
            {
                return Err(ApiError(StatusCode::FORBIDDEN, "invalid_signature"));
            }
            let revoked = home
                .service
                .netmap()
                .apply_authenticated(update.netmap.clone(), now)
                .map_err(|error| {
                    tracing::warn!(%error, "Home netmap update failed");
                    ApiError::UNAVAILABLE
                })?;
            home.host.disconnect(&revoked);
            home.snapshot.lock().map = Some(update.netmap);
            Ok(reply(StatusCode::OK, json!({"disconnected": revoked})))
        })
        .await
}
