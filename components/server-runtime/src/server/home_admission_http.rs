//! Opt-in Home ingress. The Controller installs neither extension by default.

use std::{path::Path, sync::Arc};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, rejection::JsonRejection},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use matrix_server_auth::netmap::{Netmap, NetmapFloorState, OwnerKeyPins};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    actor_ledger::{RecoveryEvidence, Startup},
    actor_runtime::ActorRuntimeHost,
    home_admission::{
        AdmissionError, AdmissionOrigin, HomeAdmissionConfig, HomeAdmissionService,
        NetmapApplyError, NetmapVerifier, SessionCreateRequest,
    },
};

mod backend;
pub mod startup;
use backend::HomeAdmissionBackend;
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
    /// Durable hosts can refuse an acknowledgement until every fence commits.
    fn try_disconnect(&self, revoked: &[String]) -> anyhow::Result<()> {
        self.disconnect(revoked);
        Ok(())
    }
}

struct Home {
    service: Box<dyn HomeAdmissionBackend>,
    home_id: String,
    daily_budget_cap_minor: i64,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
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
        let storage = host.clone();
        let verifier = NetmapVerifier::new(pins, floors, move |next| storage.persist_floors(next));
        let home_id = config.home_id.clone();
        let daily_budget_cap_minor = config.daily_budget_cap_minor;
        let service = HomeAdmissionService::open(config, directory, startup, evidence, verifier)?;
        Ok(Self::with_backend(
            parking_lot::Mutex::new(service),
            home_id,
            daily_budget_cap_minor,
            host,
        ))
    }

    /// Attach to a running SessionHome. Supply the configuration used to
    /// open its writer. TurnAdmission already owns durable floor persistence;
    /// the HTTP host verifies envelopes and disconnects revoked peers.
    pub fn from_actor_host<B: Send + Sync + 'static, E: Send + Sync + 'static>(
        runtime: Arc<ActorRuntimeHost<B, E>>,
        config: HomeAdmissionConfig,
        host: Arc<dyn HomeAdmissionHost>,
    ) -> Result<Self, AdmissionError> {
        if config.role != crate::home_admission::NodeRole::SessionHome {
            return Err(AdmissionError::NotSessionHome);
        }
        if config.home_id.trim().is_empty()
            || config.daily_budget_cap_minor < 0
            || config.wal_cap_frames == 0
        {
            return Err(AdmissionError::InvalidRequest);
        }
        Ok(Self::with_backend(
            runtime,
            config.home_id,
            config.daily_budget_cap_minor,
            host,
        ))
    }

    fn with_backend(
        service: impl HomeAdmissionBackend + 'static,
        home_id: String,
        daily_budget_cap_minor: i64,
        host: Arc<dyn HomeAdmissionHost>,
    ) -> Self {
        Self {
            home: Arc::new(tokio::sync::Mutex::new(Home {
                service: Box::new(service),
                home_id,
                daily_budget_cap_minor,
                clock: Box::new(|| chrono::Utc::now().timestamp_millis()),
                host,
            })),
        }
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/v1/home/status", get(status))
        .route("/v1/home/admit", post(create))
        .route("/v1/home/netmap/revocations", post(revoke))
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
        work: impl FnOnce(&Home, AdmissionOrigin<'_>) -> Reply + Send + 'static,
    ) -> Reply {
        // Queue asynchronously so contending requests cannot occupy the whole
        // blocking pool. Keep the guard through commit even if HTTP is cancelled.
        let guard = self.0.home.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || work(&guard, self.1.borrowed()))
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
        .run(|home, origin| {
            let (floors, fresh) = home.service.authenticated_status(origin, &home.clock)?;
            Ok(reply(
                StatusCode::OK,
                json!({
                    "home_id": home.home_id,
                    "role": "home",
                    "netmap_generation": floors.highest_seq,
                    "netmap_fresh": fresh,
                    "revoked_floors": floors.revoked_generations,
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
        .run(move |home, origin| {
            let receipt = home.service.admit_session(
                &home.home_id,
                origin,
                &SessionCreateRequest {
                    create_request_id: &payload.create_request_id,
                    actor_id: &payload.actor_id,
                    workspace: &payload.workspace,
                    day_key: &payload.day_key,
                    budget_minor: payload.budget_minor,
                    created_at_ms: payload.created_at_ms,
                },
                &home.clock,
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
        .run(move |home, _| {
            if update.signature.is_empty()
                || !home
                    .host
                    .verify_signature(&update.netmap, &update.signature)
            {
                return Err(ApiError(StatusCode::FORBIDDEN, "invalid_signature"));
            }
            let revoked = home
                .service
                .apply_netmap_revocations(update.netmap, &home.clock)
                .map_err(|error| match error {
                    NetmapApplyError::Conflict(source) => {
                        tracing::debug!(%source, "Conflicting Home netmap");
                        ApiError(StatusCode::CONFLICT, "netmap_conflict")
                    }
                    NetmapApplyError::Persistence(source) => {
                        tracing::warn!(%source, "Home netmap persistence failed");
                        ApiError::UNAVAILABLE
                    }
                })?;
            home.host.try_disconnect(&revoked).map_err(|error| {
                tracing::error!(%error, "Home peer fencing failed");
                ApiError::UNAVAILABLE
            })?;
            Ok(reply(StatusCode::OK, json!({"disconnected": revoked})))
        })
        .await
}
