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

#[cfg(test)]
mod tests;

/// Authenticate the pending request and reconcile a single consume against
/// Cardea. Called synchronously after the durable local reservation.
pub trait DeployConsumeClient: Send {
    fn consume(
        &mut self,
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
    /// Run the component trial or stage the verified Pack for pool preflight.
    /// Preserve installed writers in recovery. Never change reader floors here.
    fn trial(&mut self, component: &str, artifact: &[u8], mode: TrialMode) -> Result<()>;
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
    accepted_generation: parking_lot::RwLock<Option<String>>,
}
impl<B: PoolBackend> DeployPool<B> {
    pub fn new(backend: B, max_memory_mb: u32) -> Arc<Self> {
        Arc::new(Self {
            supervisor: PoolSupervisor::new(backend, max_memory_mb),
            max_memory_mb,
            accepted_generation: parking_lot::RwLock::new(None),
        })
    }
    pub fn acquire(&self) -> Result<InFlightLease, PoolError> {
        // Promotion switches routing before the snapshot is durable. Do not
        // hand out leases on that generation during commit or compensation.
        let lease = self.supervisor.acquire()?;
        if self.accepted_generation.read().as_ref()
            != Some(&lease.instance().generation.generation_id)
        {
            return Err(PoolError::NoActiveGeneration);
        }
        Ok(lease)
    }
    pub fn diagnostics(&self) -> PoolDiagnosticsSnapshot {
        self.supervisor.diagnostics()
    }
    pub async fn shutdown(&self) -> Result<(), PoolError> {
        self.supervisor.shutdown().await.map(|_| ())
    }
}

trait PackTrial: Send + Sync {
    fn preflight(&self, spec: &PoolGenerationSpec) -> Result<(), DeployApprovalError>;
    fn swap(&self, spec: PoolGenerationSpec) -> Result<()>;
    fn publish(&self);
    fn compensate(&self, previous: Option<&str>);
}

impl<B: PoolBackend> PackTrial for DeployPool<B> {
    fn preflight(&self, spec: &PoolGenerationSpec) -> Result<(), DeployApprovalError> {
        if let Err(error) = spec.validate(self.max_memory_mb) {
            tracing::debug!(%error, "invalid deployment generation");
            return Err(DeployApprovalError::InvalidRequest);
        }
        if matches!(self.supervisor.acquire(), Err(PoolError::Shutdown))
            || self.diagnostics().active_generation_id.as_ref() == Some(&spec.generation_id)
        {
            return Err(DeployApprovalError::InvalidRequest);
        }
        Ok(())
    }
    fn swap(&self, spec: PoolGenerationSpec) -> Result<()> {
        tokio::runtime::Handle::current().block_on(self.supervisor.swap_to_candidate(spec))?;
        Ok(())
    }
    fn publish(&self) {
        *self.accepted_generation.write() = self.diagnostics().active_generation_id;
    }
    fn compensate(&self, previous: Option<&str>) {
        let runtime = tokio::runtime::Handle::current();
        if previous.is_some() && self.diagnostics().lkg_generation_id.is_some() {
            match runtime.block_on(self.supervisor.rollback_to_lkg()) {
                Ok(_) if self.diagnostics().bundle_cas_digest.as_deref() == previous => return,
                Ok(_) => tracing::error!("pool fallback differs from accepted deployment"),
                Err(error) => tracing::error!(%error, "failed to restore accepted deployment"),
            }
        }
        if let Err(error) = runtime.block_on(self.shutdown()) {
            tracing::error!(%error, "failed to drain unaccepted deployment");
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

    // Hold the lease through compensation even if the caller disconnects.
    async fn activate(
        &self,
        request: DeployAuthorizationRequest,
        artifact: Vec<u8>,
        pool: Option<Arc<dyn PackTrial>>,
    ) -> Result<DeployAuthorizationOutcome> {
        let shared = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = shared
                .lock()
                .map_err(|error| anyhow::anyhow!("interrupted deployment: {error}"))?;
            state.activate(&request, &artifact, pool.as_deref())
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
        let pending = gate.authorize_durable(
            request,
            *now,
            store,
            |outcome| {
                if candidate.reader_version < candidate.dataset_floor
                    || (TrialMode::from(outcome) == TrialMode::Forward
                        && candidate.writer_version < candidate.installed_writer)
                {
                    return Err(DeployApprovalError::InvalidRequest);
                }
                if let (Some(pool), Some(spec)) = (pool, &candidate.generation) {
                    if spec.bundle_cas_digest != digest {
                        return Err(DeployApprovalError::TargetMismatch);
                    }
                    pool.preflight(spec)?;
                }
                Ok(())
            },
            |c, step| match step {
                ConsumeStep::Consume => client.consume(c),
                ConsumeStep::Reconcile => client.reconcile(c),
            },
        )?;
        host.trial(&request.component_id, artifact, pending.outcome().into())?;
        if let (Some(pool), Some(spec)) = (pool, candidate.generation) {
            pool.swap(spec)?;
        }
        let result = pending.commit(|record| store.accept(record));
        if result.is_err()
            && let Some(pool) = pool
        {
            pool.compensate(request.expected_current_digest.as_deref());
        }
        let outcome = result?;
        if let Some(pool) = pool {
            pool.publish();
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
