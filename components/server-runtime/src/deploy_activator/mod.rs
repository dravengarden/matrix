//! Host deployment boundary. Use one locked store per host and route all
//! mutations of each managed pool through this activator.
use anyhow::{Result, ensure};
use matrix_codeact_runtime::bluegreen_pool::{PoolBackend, PoolGenerationSpec, PoolSupervisor};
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
}

/// Trusted host inspection must verify release provenance and target, derive
/// all retained capabilities and resolve the immutable pool inputs from the
/// supplied bytes. Read floors from the installed dataset, even during recovery.
pub trait DeployHost: Send {
    fn inspect(&self, host: &str, component: &str, artifact: &[u8]) -> Result<Candidate>;
    /// Run the host-owned trial, preserving the installed writer requirement
    /// on recovery. Advance any release floor only after successful trial.
    fn trial(&mut self, component: &str, artifact: &[u8], mode: TrialMode) -> Result<()>;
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

struct State {
    store: FileDeployApprovalStore,
    gate: DeployApprovalGate,
    client: Box<dyn DeployConsumeClient>,
    host: Box<dyn DeployHost>,
    now: fn() -> i64,
}

pub struct DeployActivator(Arc<Mutex<State>>);

impl DeployActivator {
    pub fn open(
        path: impl AsRef<Path>,
        profile: ReceiptProfile,
        host: impl DeployHost + 'static,
        client: impl DeployConsumeClient + 'static,
    ) -> Result<Self> {
        let store = FileDeployApprovalStore::open(path)?;
        let gate = store.restore(profile)?;
        Ok(Self(Arc::new(Mutex::new(State {
            store,
            gate,
            client: Box::new(client),
            host: Box::new(host),
            now: || chrono::Utc::now().timestamp_millis(),
        }))))
    }

    pub async fn activate_pack<B: PoolBackend>(
        &self,
        request: DeployAuthorizationRequest,
        bundle: Vec<u8>,
        pool: Arc<PoolSupervisor<B>>,
    ) -> Result<DeployAuthorizationOutcome> {
        let runtime = tokio::runtime::Handle::current();
        self.activate(request, bundle, true, move |_, _, _, _, generation| {
            let spec = generation.ok_or_else(|| anyhow::anyhow!("missing pool generation"))?;
            runtime.block_on(pool.swap_to_candidate(spec))?;
            Ok(())
        })
        .await
    }

    pub async fn activate_component(
        &self,
        request: DeployAuthorizationRequest,
        artifact: Vec<u8>,
    ) -> Result<DeployAuthorizationOutcome> {
        self.activate(request, artifact, false, |host, id, bytes, mode, _| {
            host.trial(id, bytes, mode)
        })
        .await
    }

    // Keep the exclusive mutation lease through swap and snapshot replacement
    // even if the caller disconnects. Disk and consume I/O stay off Tokio.
    async fn activate(
        &self,
        request: DeployAuthorizationRequest,
        artifact: Vec<u8>,
        pack: bool,
        trial: impl FnOnce(
            &mut dyn DeployHost,
            &str,
            &[u8],
            TrialMode,
            Option<PoolGenerationSpec>,
        ) -> Result<()>
        + Send
        + 'static,
    ) -> Result<DeployAuthorizationOutcome> {
        let shared = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = shared
                .lock()
                .map_err(|error| anyhow::anyhow!("interrupted deployment: {error}"))?;
            let State {
                store,
                gate,
                client,
                host,
                now,
            } = &mut *state;
            ensure!(!store.requires_reopen(), "reopen deployment state");
            let digest = format!("{:x}", Sha256::digest(&artifact));
            ensure!(
                digest == request.artifact_digest,
                DeployApprovalError::TargetMismatch
            );
            let candidate =
                host.inspect(&request.target_host_id, &request.component_id, &artifact)?;
            ensure!(
                candidate.manifest == request.pack_manifest,
                DeployApprovalError::TargetMismatch
            );
            ensure!(
                pack == matches!(
                    candidate.manifest,
                    PackManifest::Pack {
                        kind: PackKind::TypeScriptActor,
                        ..
                    }
                ) && pack == candidate.generation.is_some(),
                "wrong activation path"
            );
            if let Some(spec) = &candidate.generation {
                ensure!(
                    spec.bundle_cas_digest == digest,
                    DeployApprovalError::TargetMismatch
                );
                spec.validate(3584)?;
            }
            ensure!(
                candidate.reader_version >= candidate.dataset_floor,
                "incompatible dataset reader"
            );
            let now_ms = now();
            let pending = gate.authorize(&request, now_ms, |c| {
                store.fence(c, now_ms).map_err(|error| {
                    tracing::error!(%error, "failed to reserve deployment receipt");
                    cardea_authorization::Error::Unavailable
                })?;
                let confirmation = client.consume(c)?;
                if now() / 1000 >= c.expires_at {
                    return Err(cardea_authorization::Error::Expired);
                }
                Ok(confirmation)
            })?;
            let mode = if pending.outcome() == DeployAuthorizationOutcome::RollbackToLastAccepted {
                TrialMode::Recovery
            } else {
                ensure!(
                    candidate.writer_version >= candidate.installed_writer,
                    "installed writer required"
                );
                TrialMode::Forward
            };
            trial(
                host.as_mut(),
                &request.component_id,
                &artifact,
                mode,
                candidate.generation,
            )?;
            Ok(pending.commit(|record| store.accept(record))?)
        })
        .await?
    }
}
