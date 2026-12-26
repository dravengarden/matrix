//! Both ingress modes serialize authentication and commits with their writer.
use super::*;
use crate::home_admission::SessionAdmissionReceipt;
use crate::{
    actor_ledger::{HeldEffect, Hold, Ledger, ParkedDelivery, Untold},
    actor_runtime::{CoreRows, EffectHandlers, RuntimeDiagnostics, TurnOutcome},
};
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::DrainOutcome;
use parking_lot::Mutex;
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle};

pub(super) type HomeAdmissionStatus = (NetmapFloorState, bool);

pub(super) trait HomeAdmissionBackend: Send + Sync {
    fn shutdown(&self) -> BoxFuture<'_, anyhow::Result<Option<DrainOutcome>>>;
    fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<HomeAdmissionStatus, AdmissionError>;
    fn diagnostics(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Option<RuntimeDiagnostics>, AdmissionError> {
        self.authenticated_status(origin, now)?;
        Ok(None)
    }

    /// Core's `rows` join the turn's commit.
    fn run_turn<'a>(
        &'a self,
        _: &'a Turn<'a>,
        _rows: Option<CoreRows>,
    ) -> BoxFuture<'a, anyhow::Result<TurnOutcome>> {
        Box::pin(async { Err(AdmissionError::NotSessionHome.into()) })
    }

    /// The ledger, if this Home runs actors.
    fn ledger(&self) -> Option<Ledger> {
        None
    }

    /// The committed state of `actor` in `scope`, if it has any. Blocking.
    fn actor_state(&self, _actor: &str, _scope: &str) -> anyhow::Result<Option<Value>> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Checkpoint and collect until `shutdown`, if this Home owns a ledger.
    fn spawn_maintenance(
        &self,
        _interval: Duration,
        _shutdown: watch::Receiver<bool>,
    ) -> anyhow::Result<Option<JoinHandle<()>>> {
        Ok(None)
    }

    /// Deliver queued actor input until `shutdown`.
    fn run_driver(&self, _shutdown: watch::Receiver<bool>) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    /// Run registered effects until `shutdown`.
    fn run_effects(
        &self,
        _handlers: EffectHandlers,
        _shutdown: watch::Receiver<bool>,
    ) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    /// Blocking.
    fn parked_deliveries(&self, _limit: usize) -> anyhow::Result<Vec<ParkedDelivery>> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Blocking.
    fn resolve_parked(&self, _id: i64, _retry: bool) -> anyhow::Result<bool> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Blocking.
    fn held_effects(&self, _limit: usize) -> anyhow::Result<Vec<HeldEffect>> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Blocking.
    fn release_effect(&self, _id: String) -> anyhow::Result<bool> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Blocking.
    fn held(&self) -> anyhow::Result<Vec<(Hold, i64)>> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Blocking.
    fn untold(&self) -> anyhow::Result<Vec<Untold>> {
        Err(AdmissionError::NotSessionHome.into())
    }

    /// Blocking.
    fn release_hold(&self, _id: i64) -> anyhow::Result<bool> {
        Err(AdmissionError::NotSessionHome.into())
    }

    fn admit_session(
        &self,
        home_id: &str,
        origin: AdmissionOrigin<'_>,
        request: &SessionCreateRequest<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<SessionAdmissionReceipt, AdmissionError>;
    fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError>;
}

impl HomeAdmissionBackend for Mutex<HomeAdmissionService> {
    fn shutdown(&self) -> BoxFuture<'_, anyhow::Result<Option<DrainOutcome>>> {
        Box::pin(async { Ok(None) })
    }
    fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<HomeAdmissionStatus, AdmissionError> {
        let mut service = self.lock();
        let (floors, fresh) = service.netmap().authenticated_status(origin, now())?;
        Ok((floors.clone(), fresh))
    }

    fn admit_session(
        &self,
        _: &str,
        origin: AdmissionOrigin<'_>,
        request: &SessionCreateRequest<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<SessionAdmissionReceipt, AdmissionError> {
        self.lock().admit_session(request, origin, now())
    }

    fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError> {
        self.lock().netmap().apply_authenticated_typed(map, now())
    }
}

impl<B: PoolBackend, E: ActorPackExecutor + 'static> HomeAdmissionBackend
    for Arc<ActorRuntimeHost<B, E>>
{
    fn shutdown(&self) -> BoxFuture<'_, anyhow::Result<Option<DrainOutcome>>> {
        Box::pin(ActorRuntimeHost::shutdown(self))
    }
    fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<HomeAdmissionStatus, AdmissionError> {
        ActorRuntimeHost::authenticated_status(self, origin, now)
    }

    fn diagnostics(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Option<RuntimeDiagnostics>, AdmissionError> {
        self.authenticated_status(origin, now)?;
        ActorRuntimeHost::diagnostics(self)
            .map(Some)
            .map_err(AdmissionError::Ledger)
    }

    fn run_turn<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        rows: Option<CoreRows>,
    ) -> BoxFuture<'a, anyhow::Result<TurnOutcome>> {
        Box::pin(self.turn_reply(turn, rows))
    }

    fn ledger(&self) -> Option<Ledger> {
        Some(ActorRuntimeHost::ledger(self).clone())
    }

    fn actor_state(&self, actor: &str, scope: &str) -> anyhow::Result<Option<Value>> {
        ActorRuntimeHost::actor_state(self, actor, scope)
    }

    fn spawn_maintenance(
        &self,
        interval: Duration,
        shutdown: watch::Receiver<bool>,
    ) -> anyhow::Result<Option<JoinHandle<()>>> {
        self.clone()
            .spawn_maintenance_loop(interval, shutdown)
            .map(Some)
    }

    fn run_driver(&self, shutdown: watch::Receiver<bool>) -> BoxFuture<'static, ()> {
        Box::pin(ActorRuntimeHost::run_driver(self.clone(), shutdown))
    }

    fn run_effects(
        &self,
        handlers: EffectHandlers,
        shutdown: watch::Receiver<bool>,
    ) -> BoxFuture<'static, ()> {
        Box::pin(ActorRuntimeHost::run_effects(
            self.clone(),
            handlers,
            shutdown,
        ))
    }

    fn parked_deliveries(&self, limit: usize) -> anyhow::Result<Vec<ParkedDelivery>> {
        ActorRuntimeHost::parked_deliveries(self, limit)
    }

    fn resolve_parked(&self, id: i64, retry: bool) -> anyhow::Result<bool> {
        ActorRuntimeHost::resolve_parked(self, id, retry)
    }

    fn held_effects(&self, limit: usize) -> anyhow::Result<Vec<HeldEffect>> {
        ActorRuntimeHost::held_effects(self, limit)
    }

    fn release_effect(&self, id: String) -> anyhow::Result<bool> {
        ActorRuntimeHost::release_effect(self, id)
    }

    fn held(&self) -> anyhow::Result<Vec<(Hold, i64)>> {
        ActorRuntimeHost::held(self)
    }

    fn untold(&self) -> anyhow::Result<Vec<Untold>> {
        ActorRuntimeHost::untold(self)
    }

    fn release_hold(&self, id: i64) -> anyhow::Result<bool> {
        ActorRuntimeHost::release_hold(self, id)
    }

    fn admit_session(
        &self,
        home_id: &str,
        origin: AdmissionOrigin<'_>,
        request: &SessionCreateRequest<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<SessionAdmissionReceipt, AdmissionError> {
        self.admit_session_at(home_id, request, origin, now)
    }

    fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError> {
        ActorRuntimeHost::apply_netmap_revocations(self, map, now)
    }
}

pub(super) trait PackDeployer: Send + Sync {
    fn component_id(&self) -> &str;
    fn deploy(
        &self,
        home_id: String,
        payload: DeployPayload,
    ) -> BoxFuture<'_, anyhow::Result<Value>>;
}

#[cfg(target_os = "linux")]
pub(super) struct LivePackDeployer<B> {
    pub component_id: String,
    pub pool: Arc<crate::deploy_activator::DeployPool<B>>,
    pub activator: Arc<crate::deploy_activator::DeployActivator>,
}

#[cfg(target_os = "linux")]
impl<B: PoolBackend> PackDeployer for LivePackDeployer<B> {
    fn component_id(&self) -> &str {
        &self.component_id
    }

    fn deploy(
        &self,
        home_id: String,
        payload: DeployPayload,
    ) -> BoxFuture<'_, anyhow::Result<Value>> {
        use crate::deploy_activator::ActorPackArtifact;
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use matrix_server_auth::deploy_approval::{
            CardeaApprovalProof, DeployAuthorizationOutcome, DeployAuthorizationRequest,
        };
        Box::pin(async move {
            let artifact = STANDARD.decode(payload.artifact_base64).map_err(|error| {
                tracing::debug!(%error, "invalid pack artifact base64");
                DeployApprovalError::InvalidRequest
            })?;
            anyhow::ensure!(!artifact.is_empty(), DeployApprovalError::InvalidRequest);
            let pack_manifest = match payload.pack_manifest {
                Some(manifest) => manifest,
                None => ActorPackArtifact::parse_manifest(&artifact, &self.component_id)?,
            };
            let request = DeployAuthorizationRequest {
                target_host_id: home_id.clone(),
                component_id: self.component_id.clone(),
                artifact_digest: payload.artifact_digest.clone(),
                expected_current_digest: payload.expected_current_digest,
                release_id: payload.release_id.clone(),
                pack_manifest,
                approval_proof: payload.approval_proof.map(|proof| CardeaApprovalProof {
                    intent_id: proof.intent_id,
                    request_id: proof.request_id,
                    revision: proof.revision,
                    receipt: proof.receipt,
                }),
            };
            let outcome = match self
                .activator
                .activate_pack(request, artifact, self.pool.clone())
                .await?
            {
                DeployAuthorizationOutcome::Normal => "normal",
                DeployAuthorizationOutcome::RollbackToLastAccepted => "rollback_to_last_accepted",
                DeployAuthorizationOutcome::CardeaApproved => "cardea_approved",
            };
            let pool = self.pool.diagnostics();
            Ok(json!({
                "target_host_id": home_id, "component_id": self.component_id,
                "artifact_digest": payload.artifact_digest, "release_id": payload.release_id,
                "outcome": outcome, "active_generation": pool.active_generation_id,
                "lkg_generation": pool.lkg_generation_id,
            }))
        })
    }
}
