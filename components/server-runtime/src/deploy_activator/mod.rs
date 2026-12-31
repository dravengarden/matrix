//! Host deployment boundary. Use one locked store per host and route all
//! mutations of each managed pool through this activator.
use anyhow::{Result, ensure};
use matrix_codeact_runtime::bluegreen_pool::{
    InFlightLease, PoolBackend, PoolDiagnosticsSnapshot, PoolError, PoolGenerationSpec,
    PoolSupervisor,
};
use matrix_server_auth::{deploy_approval::*, netmap::PackKind};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

mod cardea_v4_client;
#[cfg(target_os = "linux")]
mod pack_host;
pub use cardea_v4_client::{CardeaV4DeployConsumeClient, DeployReceiptProfile};
#[cfg(target_os = "linux")]
pub use pack_host::{ActorPackArtifact, LocalPackDeployHost, PackProvenance, PackReject};

#[cfg(test)]
mod tests;

/// Authenticate the pending request and reconcile a single consume against
/// Cardea. Only consume and reconcile run after the durable reservation.
pub trait DeployConsumeClient: Send {
    fn preflight_consume(&self) -> Result<(), DeployApprovalError> {
        Ok(())
    }

    fn consume(
        &self,
        consumption: &Consumption,
    ) -> cardea_authorization::Result<ConsumptionConfirmation>;
    /// Return only an authenticated matching consumed result from /reconcile.
    /// Unknown or inconclusive status must not dispatch another effect.
    fn reconcile(
        &self,
        consumption: &Consumption,
    ) -> cardea_authorization::Result<ConsumptionConfirmation>;
}

/// Trusted host inspection must verify release provenance and target, derive
/// all retained capabilities and resolve the immutable pool inputs from the
/// supplied bytes. Read floors from the installed dataset, even during recovery.
pub trait DeployHost: Send {
    fn inspect(&self, host: &str, component: &str, artifact: &[u8]) -> Result<Candidate>;
    fn accepted_artifact(&self, _host: &str, _component: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    /// Raw bundles use the artifact digest. Containers bind their module separately.
    fn bundle_digest(&self, artifact: &[u8]) -> Result<String> {
        Ok(crate::digest::hex_sha256(artifact))
    }
    fn is_lkg(&self, _request: &DeployAuthorizationRequest) -> bool {
        false
    }
    /// Run the component trial or stage the verified Pack for pool preflight.
    /// Preserve installed writers in recovery. Never change reader floors here.
    fn trial(&mut self, component: &str, artifact: &[u8], mode: TrialMode) -> Result<()>;
    /// Release a failed trial without disturbing the last accepted deployment.
    fn discard_trial(&mut self, _uncertain: bool) {}
    /// Resolve the trusted release by digest and idempotently advance its
    /// reader floor. Never lower the dataset or portable bootstrap floor.
    fn advance_floor(&mut self, accepted: &AcceptedReleaseRecord) -> Result<()>;
}

pub struct Candidate {
    pub manifest: PackManifest,
    pub generation: Option<PoolGenerationSpec>,
    pub dataset_floor: u64,
    pub reader_version: u64,
    pub installed_writer: Option<u64>,
    pub writer_version: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrialMode {
    Forward,
    Recovery,
}

impl From<DeployAuthorizationOutcome> for TrialMode {
    fn from(outcome: DeployAuthorizationOutcome) -> Self {
        match outcome {
            DeployAuthorizationOutcome::RollbackToLastAccepted => Self::Recovery,
            DeployAuthorizationOutcome::Normal | DeployAuthorizationOutcome::CardeaApproved => {
                Self::Forward
            }
        }
    }
}

/// Build the supervisor and its admission limit together. Expose routing to
/// consumers while keeping promotion under the deployment lock.
pub struct DeployPool<B> {
    supervisor: Arc<PoolSupervisor<B>>,
    max_memory_mb: u32,
}
impl<B: PoolBackend> DeployPool<B> {
    pub fn new(backend: B, max_memory_mb: u32) -> Arc<Self> {
        Arc::new(Self {
            supervisor: PoolSupervisor::new(backend, max_memory_mb),
            max_memory_mb,
        })
    }
    pub(crate) fn supervisor(&self) -> Arc<PoolSupervisor<B>> {
        self.supervisor.clone()
    }
    pub fn acquire(&self) -> Result<InFlightLease, PoolError> {
        self.supervisor.acquire()
    }
    pub fn diagnostics(&self) -> PoolDiagnosticsSnapshot {
        self.supervisor.diagnostics()
    }
    pub async fn shutdown(&self) -> Result<(), PoolError> {
        self.supervisor.shutdown().await.map(|_| ())
    }
}

trait PackTrial: Send + Sync {
    fn preflight(
        &self,
        spec: &PoolGenerationSpec,
        recovery: bool,
    ) -> Result<(), DeployApprovalError>;
    fn swap(
        &self,
        spec: PoolGenerationSpec,
        recovery: bool,
        pending: PendingDeployment<'_>,
        store: &mut FileDeployApprovalStore,
    ) -> Result<()>;
}

impl<B: PoolBackend> PackTrial for DeployPool<B> {
    fn preflight(
        &self,
        spec: &PoolGenerationSpec,
        recovery: bool,
    ) -> Result<(), DeployApprovalError> {
        if let Err(error) = spec.validate(self.max_memory_mb) {
            tracing::debug!(%error, "invalid deployment generation");
            return Err(DeployApprovalError::InvalidRequest);
        }
        if matches!(self.supervisor.acquire(), Err(PoolError::Shutdown))
            || (self.diagnostics().active_generation_id.as_ref() == Some(&spec.generation_id)
                && (!recovery
                    || tokio::runtime::Handle::current()
                        .block_on(self.supervisor.is_active_alive())))
        {
            return Err(DeployApprovalError::InvalidRequest);
        }
        Ok(())
    }
    fn swap(
        &self,
        spec: PoolGenerationSpec,
        recovery: bool,
        pending: PendingDeployment<'_>,
        store: &mut FileDeployApprovalStore,
    ) -> Result<()> {
        let accept = || {
            pending
                .commit(|record| store.accept(record))
                .map(|_| ())
                .map_err(|error| {
                    tracing::error!(%error, "failed to accept deployment");
                    PoolError::AcceptanceFailed
                })
        };
        let result = if recovery {
            self.supervisor.rollback_to_lkg_with_accept(spec, accept)
        } else {
            self.supervisor.swap_to_candidate_with_accept(spec, accept)
        };
        match result {
            Ok(_) => Ok(()),
            Err(PoolError::AcceptanceFailed) => Err(DeployApprovalError::PersistenceFailed.into()),
            Err(error) => Err(error.into()),
        }
    }
}

struct State {
    store: FileDeployApprovalStore,
    gate: DeployApprovalGate,
    client: Box<dyn DeployConsumeClient>,
    host: Box<dyn DeployHost>,
    now: fn() -> i64,
    floor_pending: bool,
}

pub struct DeployActivator(Arc<Mutex<State>>);

impl DeployActivator {
    pub fn open(
        path: impl AsRef<Path>,
        profile: ReceiptProfile,
        mut host: impl DeployHost + 'static,
        client: impl DeployConsumeClient + 'static,
    ) -> Result<Self> {
        let store = FileDeployApprovalStore::open(path)?;
        let gate = store.restore(profile)?;
        for record in store.accepted() {
            host.advance_floor(record)?;
        }
        Ok(Self(Arc::new(Mutex::new(State {
            store,
            gate,
            client: Box::new(client),
            host: Box::new(host),
            now: || chrono::Utc::now().timestamp_millis(),
            floor_pending: false,
        }))))
    }

    /// Restore through the normal gate so the accepted bytes must still meet
    /// today's host policy, without replaying a previous approval.
    pub async fn restore_accepted_pack<B: PoolBackend>(
        &self,
        target_host_id: &str,
        component_id: &str,
        pool: Arc<DeployPool<B>>,
    ) -> Result<Option<DeployAuthorizationOutcome>> {
        let target_host_id = target_host_id.to_owned();
        let component_id = component_id.to_owned();
        self.with_state(move |state| {
            let Some(record) = state.store.accepted().iter().find(|record| {
                record.target_host_id == target_host_id && record.component_id == component_id
            }) else {
                return Ok(None);
            };
            let artifact = state
                .host
                .accepted_artifact(&target_host_id, &component_id)?
                .ok_or_else(|| anyhow::anyhow!("missing accepted Pack artifact"))?;
            let request = DeployAuthorizationRequest {
                target_host_id,
                component_id,
                pack_manifest: record.manifest.clone(),
                artifact_digest: record.artifact_digest.clone(),
                expected_current_digest: Some(record.artifact_digest.clone()),
                release_id: "startup-recovery".into(),
                approval_proof: None,
            };
            state
                .activate(&request, &artifact, Some(pool.as_ref()))
                .map(Some)
        })
        .await
    }

    pub async fn activate_pack<B: PoolBackend>(
        &self,
        request: DeployAuthorizationRequest,
        bundle: Vec<u8>,
        pool: Arc<DeployPool<B>>,
    ) -> Result<DeployAuthorizationOutcome> {
        self.activate(request, bundle, Some(pool)).await
    }
    pub async fn activate_component(
        &self,
        request: DeployAuthorizationRequest,
        artifact: Vec<u8>,
    ) -> Result<DeployAuthorizationOutcome> {
        self.activate(request, artifact, None).await
    }

    async fn activate(
        &self,
        request: DeployAuthorizationRequest,
        artifact: Vec<u8>,
        pool: Option<Arc<dyn PackTrial>>,
    ) -> Result<DeployAuthorizationOutcome> {
        self.with_state(move |state| state.activate(&request, &artifact, pool.as_deref()))
            .await
    }

    // Keep the transaction alive through acceptance and drain on disconnect.
    async fn with_state<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut State) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let shared = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = shared
                .lock()
                .map_err(|error| anyhow::anyhow!("interrupted deployment: {error}"))?;
            work(&mut state)
        })
        .await?
    }
}

impl State {
    fn activate(
        &mut self,
        request: &DeployAuthorizationRequest,
        artifact: &[u8],
        pool: Option<&dyn PackTrial>,
    ) -> Result<DeployAuthorizationOutcome> {
        let Self {
            store,
            gate,
            client,
            host,
            now,
            floor_pending,
        } = self;
        ensure!(
            !store.requires_reopen() && !*floor_pending,
            "reopen deployment state"
        );
        let digest = format!("{:x}", Sha256::digest(artifact));
        ensure!(
            digest == request.artifact_digest,
            DeployApprovalError::TargetMismatch
        );
        let candidate = host.inspect(&request.target_host_id, &request.component_id, artifact)?;
        ensure!(
            candidate.manifest == request.pack_manifest,
            DeployApprovalError::TargetMismatch
        );
        ensure!(
            pool.is_some()
                == matches!(
                    candidate.manifest,
                    PackManifest::Pack {
                        kind: PackKind::TypeScriptActor,
                        ..
                    }
                )
                && pool.is_some() == candidate.generation.is_some(),
            "wrong activation path"
        );
        let bundle = if pool.is_some() {
            Some(host.bundle_digest(artifact)?)
        } else {
            None
        };
        let lkg = host.is_lkg(request);
        let pending = gate.authorize_durable(
            request,
            *now,
            store,
            |outcome, step| {
                if candidate.reader_version < candidate.dataset_floor
                    || (TrialMode::from(outcome) == TrialMode::Forward
                        && candidate.writer_version < candidate.installed_writer)
                {
                    return Err(DeployApprovalError::InvalidRequest);
                }
                if let (Some(pool), Some(spec)) = (pool, &candidate.generation) {
                    if Some(&spec.bundle_cas_digest) != bundle.as_ref() {
                        return Err(DeployApprovalError::TargetMismatch);
                    }
                    pool.preflight(spec, lkg || TrialMode::from(outcome) == TrialMode::Recovery)?;
                }
                if step == Some(ConsumeStep::Consume) {
                    client.preflight_consume()?;
                }
                Ok(())
            },
            |c, step| match step {
                ConsumeStep::Consume => client.consume(c),
                ConsumeStep::Reconcile => client.reconcile(c),
            },
        )?;
        // Only identify a normal, independently authorized redeployment as
        // recovery after the gate has checked the current digest and floors.
        // LKG membership never grants permission or relaxes writer checks.
        let outcome = match pending.outcome() {
            DeployAuthorizationOutcome::Normal if lkg => {
                DeployAuthorizationOutcome::RollbackToLastAccepted
            }
            other => other,
        };
        let mode = TrialMode::from(outcome);
        host.trial(&request.component_id, artifact, mode)?;
        if let (Some(pool), Some(spec)) = (pool, candidate.generation) {
            if let Err(error) = pool.swap(spec, lkg || mode == TrialMode::Recovery, pending, store)
            {
                host.discard_trial(store.requires_reopen());
                return Err(error);
            }
        } else {
            pending.commit(|record| store.accept(record))?;
        }
        *floor_pending = true;
        let record = store
            .accepted()
            .iter()
            .find(|r| {
                r.component_id == request.component_id && r.target_host_id == request.target_host_id
            })
            .ok_or(DeployApprovalError::PersistenceFailed)?;
        host.advance_floor(record)?;
        *floor_pending = false;
        Ok(outcome)
    }
}
