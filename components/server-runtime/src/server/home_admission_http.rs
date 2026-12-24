//! Opt-in Home ingress. The Controller installs neither extension by default.

use std::{path::Path, sync::Arc};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, rejection::JsonRejection},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use matrix_codeact_runtime::bluegreen_pool::{PoolBackend, PoolError};
use matrix_server_auth::deploy_approval::{DeployApprovalError, PackManifest};
use matrix_server_auth::netmap::{Netmap, NetmapFloorState, OwnerKeyPins};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    actor_ledger::{RecoveryEvidence, Startup, TransitionPriority, is_reserved},
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost, Turn},
    home_admission::{
        AdmissionError, AdmissionOrigin, HomeAdmissionConfig, HomeAdmissionService,
        NetmapApplyError, NetmapVerifier, SessionCreateRequest,
    },
};

mod backend;
mod deliveries;
mod epoch_record;
mod local_actor;
pub mod startup;
/// A Home with the real Automation Pack.
#[cfg(all(test, target_os = "linux"))]
pub(crate) use startup::tests::pack_deploy_tests::automation_pack_tests::Automations;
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

pub const NETMAP_JWS_TYP: &str = "cardea-netmap+jwt";
pub const MAX_NETMAP_JWS_LEN: usize = 120 * 1024;

#[derive(Debug)]
pub enum NetmapVerifyError {
    PayloadTooLarge,
    InvalidSignature,
    InvalidPayload,
}

/// Required host bindings. All callbacks run on blocking threads.
pub trait HomeAdmissionHost: Send + Sync + 'static {
    /// Authenticate the complete Cardea payload, including sequence, deadline
    /// and removals, against trusted keys independent of the submitted map.
    fn verify_signed_netmap(&self, signed_netmap: &str) -> Result<Netmap, NetmapVerifyError>;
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
    service: Arc<dyn backend::HomeAdmissionBackend>,
    /// One per Pack component. The first serves requests that name none.
    deployers: Vec<Arc<dyn backend::PackDeployer>>,
    home_id: String,
    daily_budget_cap_minor: i64,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
    host: Arc<dyn HomeAdmissionHost>,
    origins: Option<Arc<crate::file_origin::Origins>>,
}

pub struct HomeAdmissionHttpService {
    home: Arc<tokio::sync::Mutex<Home>>,
    /// The running effects, and the signal that ends them.
    effects: parking_lot::Mutex<Option<local_actor::Effects>>,
    /// The texts of draft changes on their way to the library of this Home.
    pub(in crate::server) drafts: crate::store::library::documents::Beside,
    /// None while no session belongs to an actor of this Home.
    pub sessions: Option<Arc<dyn super::session_actor::service::SessionActors>>,
}

impl HomeAdmissionHttpService {
    pub async fn shutdown(
        &self,
    ) -> anyhow::Result<Option<matrix_codeact_runtime::bluegreen_pool::DrainOutcome>> {
        self.effects_ended().await;
        let backend = self.home.lock().await.service.clone();
        backend.shutdown().await
    }

    /// Keep the ledger's WAL and unreferenced Objects bounded while the
    /// Controller serves. SQLite checkpoints nothing on its own here.
    pub async fn start_maintenance(
        &self,
        interval: std::time::Duration,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> anyhow::Result<Option<tokio::task::JoinHandle<()>>> {
        let backend = self.home.lock().await.service.clone();
        backend.spawn_maintenance(interval, shutdown)
    }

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
    pub fn from_actor_host<B: PoolBackend, E: ActorPackExecutor + 'static>(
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
        service: impl backend::HomeAdmissionBackend + 'static,
        home_id: String,
        daily_budget_cap_minor: i64,
        host: Arc<dyn HomeAdmissionHost>,
    ) -> Self {
        Self {
            home: Arc::new(tokio::sync::Mutex::new(Home {
                service: Arc::new(service),
                deployers: Vec::new(),
                home_id,
                daily_budget_cap_minor,
                clock: Box::new(|| chrono::Utc::now().timestamp_millis()),
                host,
                origins: None,
            })),
            effects: parking_lot::Mutex::default(),
            drafts: Default::default(),
            sessions: None,
        }
    }

    /// Show in the diagnostics which database files were restored.
    pub async fn show_origins(&self, origins: Arc<crate::file_origin::Origins>) {
        self.home.lock().await.origins = Some(origins);
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/v1/home/diagnostics", get(diagnostics))
        .route("/v1/home/actors/turn", post(turn))
        .route("/v1/home/status", get(status))
        .route("/v1/home/admit", post(create))
        .route("/api/home-admission/v1/diagnostics", get(diagnostics))
        .route("/api/home-admission/v1/actors/turn", post(turn))
        .route(
            "/api/home-admission/v1/deliveries",
            get(deliveries::list).post(deliveries::resolve),
        )
        .route("/api/home-admission/v1/status", get(status))
        .route("/api/home-admission/v1/sessions", post(create))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .merge(
            Router::new()
                .route("/v1/home/netmap/revocations", post(revoke))
                .route("/api/home-admission/v1/netmap/revocations", post(revoke))
                .layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .merge(
            Router::new()
                .route("/v1/home/packs/deploy", post(deploy))
                .route("/api/home-admission/v1/packs/deploy", post(deploy))
                .layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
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
    async fn run<T: Send + 'static>(
        self,
        work: impl FnOnce(&Home, AdmissionOrigin<'_>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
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
    const PACK_UNAVAILABLE: Self = Self(StatusCode::SERVICE_UNAVAILABLE, "pack_unavailable");

    fn runtime(error: AdmissionError) -> Self {
        match error {
            AdmissionError::RemoteAuthStale => Self(StatusCode::FORBIDDEN, "forbidden"),
            AdmissionError::NotSessionHome => Self::PACK_UNAVAILABLE,
            other => other.into(),
        }
    }

    fn turn(error: anyhow::Error) -> Self {
        if matches!(
            error.downcast_ref::<PoolError>(),
            Some(PoolError::NoActiveGeneration | PoolError::Shutdown)
        ) {
            return Self::PACK_UNAVAILABLE;
        }
        if error.is::<serde_json::Error>() {
            return Self(StatusCode::BAD_GATEWAY, "invalid_pack_output");
        }
        let error = match error.downcast::<AdmissionError>() {
            Ok(error) => return Self::runtime(error),
            Err(error) => error,
        };
        // Like actor_runtime::session::commit_error, match only known K1
        // refusals. Never expose the underlying ledger or executor message.
        match error.to_string().as_str() {
            "operation conflict" => Self(StatusCode::CONFLICT, "operation_conflict"),
            "stale revision" => Self(StatusCode::CONFLICT, "stale_revision"),
            "daily budget exhausted" => Self(StatusCode::TOO_MANY_REQUESTS, "budget_exhausted"),
            "component mismatch" => Self::TARGET_MISMATCH,
            "actor unavailable" => Self(StatusCode::CONFLICT, "actor_unavailable"),
            _ => Self::UNAVAILABLE,
        }
    }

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

async fn diagnostics(ingress: Ingress) -> Reply {
    ingress
        .run(|home, origin| {
            let d = home
                .service
                .diagnostics(origin, &home.clock)
                .map_err(ApiError::runtime)?
                .ok_or(ApiError::UNAVAILABLE)?;
            let mut body = json!({
                    "home_id": home.home_id,
                    "active_generation": d.active_generation,
                    "lkg_generation": d.lkg_generation,
                    "in_flight": d.in_flight,
                    "draining": d.draining,
                    "epoch": d.epoch,
                    "wal_frames": d.wal_frames,
                    "unsettled_effects": d.unsettled_effects,
                    "components": d.components,
                    "pending_deliveries": d.deliveries.pending,
                    "parked_deliveries": d.deliveries.parked,
            });
            if let Some(origins) = &home.origins {
                body["files"] = origins.report();
            }
            Ok(reply(StatusCode::OK, body))
        })
        .await
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Priority {
    #[default]
    Foreground,
    Background,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TurnPayload {
    actor: String,
    /// The Pack component that runs the actor. Defaults to the first one.
    component_id: Option<String>,
    owner_scope: Option<String>,
    op_id: String,
    input: Value,
    #[serde(default)]
    priority: Priority,
}

const RESERVED: &str = "matrix.";

async fn turn(ingress: Ingress, body: Result<Json<TurnPayload>, JsonRejection>) -> Reply {
    let Json(payload) = body?;
    if payload.actor.trim().is_empty() || payload.op_id.trim().is_empty() {
        return Err(ApiError::INVALID);
    }
    // The host's own names, operations and input types cannot be claimed.
    let input_type = payload.input.get("type").and_then(Value::as_str);
    if is_reserved(&payload.actor)
        || payload.op_id.starts_with(RESERVED)
        || input_type.is_some_and(|t| t.starts_with(RESERVED))
    {
        return Err(ApiError::INVALID);
    }
    let origin = ingress.1.clone();
    let component = payload.component_id.clone();
    // Sample the writer epoch after authentication. Drop the ingress guard
    // before evaluation so a signed revocation can fence the pending commit.
    let (service, home_epoch, owner_scope) = ingress
        .run(move |home, origin| {
            // A legacy caller can assert the Home ID, never select a namespace.
            if payload
                .owner_scope
                .as_ref()
                .is_some_and(|scope| scope != &home.home_id)
            {
                return Err(ApiError(StatusCode::FORBIDDEN, "scope_mismatch"));
            }
            let d = home
                .service
                .diagnostics(origin, &home.clock)
                .map_err(ApiError::runtime)?
                .ok_or(ApiError::PACK_UNAVAILABLE)?;
            let active = match &component {
                None => d.active_generation.is_some(),
                Some(name) => d
                    .components
                    .iter()
                    .any(|c| c.component_id == *name && c.active_generation.is_some()),
            };
            if !active {
                return Err(ApiError::PACK_UNAVAILABLE);
            }
            Ok((home.service.clone(), d.epoch, home.home_id.clone()))
        })
        .await?;
    let receipt = service
        .run_turn(
            &Turn {
                actor: &payload.actor,
                component: payload.component_id.as_deref(),
                delivery: None,
                owner_scope: &owner_scope,
                op_id: &payload.op_id,
                origin: origin.borrowed(),
                home_epoch,
                created_at_ms: chrono::Utc::now().timestamp_millis(),
                priority: match payload.priority {
                    Priority::Foreground => TransitionPriority::Foreground,
                    Priority::Background => TransitionPriority::Background,
                },
                input: payload.input,
            },
            None,
        )
        .await
        .map_err(ApiError::turn)?
        .receipt;
    Ok(reply(
        StatusCode::OK,
        json!({
            "actor_id": payload.actor,
            "op_id": payload.op_id,
            "receipt_id": receipt.id,
            "revision": receipt.revision,
            "replayed": receipt.replay,
        }),
    ))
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
    signed_netmap: String,
}

async fn revoke(ingress: Ingress, body: Result<Json<SignedUpdate>, JsonRejection>) -> Reply {
    if !matches!(ingress.1, VerifiedHomeAdmissionOrigin::LocalLoopback) {
        return Err(AdmissionError::PeerRoleDenied.into());
    }
    let Json(update) = body?;
    ingress
        .run(move |home, _| {
            let netmap = home
                .host
                .verify_signed_netmap(&update.signed_netmap)
                .map_err(|error| match error {
                    NetmapVerifyError::PayloadTooLarge => {
                        ApiError(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large")
                    }
                    NetmapVerifyError::InvalidSignature => {
                        ApiError(StatusCode::FORBIDDEN, "invalid_signature")
                    }
                    NetmapVerifyError::InvalidPayload => ApiError::INVALID,
                })?;
            let revoked = home
                .service
                .apply_netmap_revocations(netmap, &home.clock)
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct DeployProof {
    intent_id: String,
    request_id: String,
    revision: i64,
    receipt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct DeployPayload {
    target_host_id: Option<String>,
    component_id: Option<String>,
    artifact_digest: String,
    expected_current_digest: Option<String>,
    release_id: String,
    artifact_base64: String,
    pack_manifest: Option<PackManifest>,
    approval_proof: Option<DeployProof>,
}

struct LocalDeploy(Arc<HomeAdmissionHttpService>);

impl<S: Send + Sync + 'static> FromRequestParts<S> for LocalDeploy {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let Ingress(service, origin) = Ingress::from_request_parts(parts, state).await?;
        if !matches!(origin, VerifiedHomeAdmissionOrigin::LocalLoopback) {
            return Err(AdmissionError::PeerRoleDenied.into());
        }
        Ok(Self(service))
    }
}

async fn deploy(
    LocalDeploy(service): LocalDeploy,
    body: Result<Json<DeployPayload>, JsonRejection>,
) -> Reply {
    let (deployer, home_id, payload) = {
        let home = service.home.lock().await;
        let first = home.deployers.first().ok_or(ApiError::PACK_UNAVAILABLE)?;
        let Json(payload) = body?;
        if payload
            .target_host_id
            .as_ref()
            .is_some_and(|id| id != &home.home_id)
        {
            return Err(ApiError::TARGET_MISMATCH);
        }
        let deployer = match payload.component_id.as_deref() {
            None => first,
            Some(id) => home
                .deployers
                .iter()
                .find(|deployer| deployer.component_id() == id)
                .ok_or(ApiError::TARGET_MISMATCH)?,
        };
        (deployer.clone(), home.home_id.clone(), payload)
    };
    let value = deployer
        .deploy(home_id, payload)
        .await
        .map_err(ApiError::deploy)?;
    Ok(reply(StatusCode::OK, value))
}

impl ApiError {
    const TARGET_MISMATCH: Self = Self(StatusCode::CONFLICT, "target_mismatch");
    const DEPLOY_UNAVAILABLE: Self = Self(StatusCode::SERVICE_UNAVAILABLE, "deploy_unavailable");

    fn deploy(error: anyhow::Error) -> Self {
        use DeployApprovalError as Approval;
        #[cfg(target_os = "linux")]
        if let Some(reject) = error.downcast_ref::<crate::deploy_activator::PackReject>() {
            use crate::deploy_activator::PackReject::*;
            return match reject {
                InvalidArtifact => Self::INVALID,
                TargetMismatch => Self::TARGET_MISMATCH,
                UntrustedProvenance => Self(StatusCode::FORBIDDEN, "untrusted_pack_provenance"),
                UndeclaredAuthority => Self(StatusCode::FORBIDDEN, "undeclared_pack_authority"),
            };
        }
        if error.is::<serde_json::Error>() {
            return Self::INVALID;
        }
        if let Some(reason) = error.downcast_ref::<Approval>() {
            return match reason {
                Approval::InvalidRequest => Self::INVALID,
                Approval::MissingApproval => Self(StatusCode::FORBIDDEN, "approval_required"),
                Approval::ReceiptVerificationFailed => {
                    Self(StatusCode::FORBIDDEN, "invalid_receipt")
                }
                Approval::ReceiptExpired => Self(StatusCode::FORBIDDEN, "receipt_expired"),
                Approval::ReceiptNotYetValid => {
                    Self(StatusCode::FORBIDDEN, "receipt_not_yet_valid")
                }
                Approval::TargetMismatch => Self::TARGET_MISMATCH,
                Approval::ReceiptReplayed => Self(StatusCode::CONFLICT, "receipt_replayed"),
                Approval::PersistenceFailed => Self::DEPLOY_UNAVAILABLE,
            };
        }
        match error.downcast_ref::<PoolError>() {
            Some(PoolError::InvalidMemory | PoolError::InvalidDigest(_)) => Self::INVALID,
            Some(
                PoolError::SpawnFailed(_)
                | PoolError::PreflightFailed(_)
                | PoolError::PreflightTimeout(_),
            ) => Self(StatusCode::BAD_GATEWAY, "pack_activation_failed"),
            Some(
                PoolError::Shutdown
                | PoolError::NoActiveGeneration
                | PoolError::NoRollbackTarget
                | PoolError::MultithreadedUnavailable,
            ) => Self::PACK_UNAVAILABLE,
            _ => Self::DEPLOY_UNAVAILABLE,
        }
    }
}
