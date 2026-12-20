//! Actor ABI v1. Trusted ingress chooses scope, origin, epoch and time. A Pack
//! sees only its input and snapshot and can propose, never dispatch, effects.
//! Keep the Home writer exclusive and release its lock before every await.

mod admission;
mod effects;
mod envelope;
mod maintenance;
mod resources;
mod session;
#[cfg(test)]
pub(crate) mod tests;

pub use admission::TurnAdmission;
pub use effects::{BudgetSettlement, DispatchReceipt, RetryProof};
pub use envelope::ActorSnapshot;
pub use maintenance::MaintenanceReport;

use anyhow::Result;
use matrix_codeact_runtime::bluegreen_pool::{
    DrainOutcome, PoolBackend, PoolGenerationSpec, PoolInstance, PoolSupervisor, SwapOutcome,
};
use matrix_server_auth::netmap::Netmap;
use parking_lot::Mutex;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::actor_ledger::{
    HomeWriter, LocalCas, ObjectRef, Receipt, RecoveryEvidence, TransitionPriority,
};
use crate::home_admission::{AdmissionOrigin, NetmapApplyError};

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashPoint {
    BeforeCommit,
    AfterCommit,
    BeforeSend,
    AfterSend,
    BeforeSettle,
    AfterSettle,
}

impl CrashPoint {
    fn hit(self) {
        #[cfg(test)]
        tests::crash_at(self);
    }
}

pub struct Turn<'a> {
    pub actor: &'a str,
    pub owner_scope: &'a str,
    pub origin: AdmissionOrigin<'a>,
    pub home_epoch: i64,
    pub op_id: &'a str,
    pub created_at_ms: i64,
    pub priority: TransitionPriority,
    pub input: Value,
}

/// Address the exact workerd launch, including when rollback reuses a digest.
/// Return one SDK TransitionEnvelope. No side effects during evaluation.
pub trait ActorPackExecutor: Send + Sync {
    fn execute(
        &self,
        instance: &PoolInstance,
        snapshot: &ActorSnapshot,
        op_id: &str,
        input: &Value,
    ) -> impl Future<Output = Result<Value>> + Send;
}

/// Deterministic adapter for submitting an already computed SDK proposal.
pub struct ProposalExecutor;

impl ActorPackExecutor for ProposalExecutor {
    async fn execute(
        &self,
        _: &PoolInstance,
        _: &ActorSnapshot,
        _: &str,
        input: &Value,
    ) -> Result<Value> {
        Ok(input.clone())
    }
}

#[derive(Debug)]
pub struct RuntimeDiagnostics {
    pub active_generation: Option<String>,
    pub lkg_generation: Option<String>,
    /// Includes retired launches still draining.
    pub in_flight: usize,
    pub draining: bool,
    pub epoch: i64,
    pub wal_frames: u64,
    pub unsettled_effects: u64,
}

struct Home {
    resources_fenced: bool,
    writer: HomeWriter,
    admission: TurnAdmission,
}

struct InFlight<'a>(&'a AtomicUsize);
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct GenerationPins {
    active: Vec<ObjectRef>,
    lkg: Vec<ObjectRef>,
}

pub struct ActorRuntimeHost<B, E> {
    home: Mutex<Home>,
    cas: LocalCas,
    executor: E,
    pool: Arc<PoolSupervisor<B>>,
    pins: Arc<tokio::sync::Mutex<GenerationPins>>,
    turns: AtomicUsize,
}

impl<B: PoolBackend, E: ActorPackExecutor> ActorRuntimeHost<B, E> {
    /// Supply the sole writer opened with current Machine recovery evidence.
    pub fn new(
        writer: HomeWriter,
        admission: TurnAdmission,
        backend: B,
        max_memory_mb: u32,
        executor: E,
    ) -> Self {
        Self {
            cas: writer.cas().clone(),
            home: Mutex::new(Home {
                writer,
                admission,
                resources_fenced: false,
            }),
            executor,
            pool: PoolSupervisor::new(backend, max_memory_mb),
            pins: Arc::default(),
            turns: AtomicUsize::new(0),
        }
    }

    pub fn cas(&self) -> &LocalCas {
        &self.cas
    }

    pub fn diagnostics(&self) -> Result<RuntimeDiagnostics> {
        let home = self.home.lock();
        let checkpoints = home.writer.checkpoints();
        let unsettled_effects = checkpoints.with_reader(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM effects WHERE charged IS NULL",
                [],
                |r| r.get(0),
            )?)
        })?;
        let pool = self.pool.diagnostics();
        Ok(RuntimeDiagnostics {
            active_generation: pool.active_generation_id,
            lkg_generation: pool.lkg_generation_id,
            in_flight: self.turns.load(Ordering::SeqCst),
            draining: pool.draining,
            epoch: home.writer.epoch()?,
            wal_frames: checkpoints.status().total_frames,
            unsettled_effects,
        })
    }

    /// Apply a Cardea-authenticated map. Close the returned connections before
    /// serving more traffic. In-flight proposals must pass the new floor too.
    pub fn apply_authenticated(&self, map: Netmap) -> Result<Vec<String>> {
        self.apply_netmap_revocations(map, now_ms())
            .map_err(|error| match error {
                NetmapApplyError::Conflict(source) | NetmapApplyError::Persistence(source) => {
                    source
                }
            })
    }

    pub fn replay_journal(&self, evidence: RecoveryEvidence<'_>) -> Result<()> {
        self.home.lock().writer.replay_journal(evidence)
    }

    /// Only submit an admitted frozen candidate. Keep all three publications
    /// pinned until retirement, including while the previous Pack is LKG.
    pub async fn swap_generation(&self, spec: PoolGenerationSpec) -> Result<SwapOutcome> {
        let cas = self.cas.clone();
        let pool = self.pool.clone();
        let pins = self.pins.clone();
        // The supervisor finishes an admitted promotion even on cancellation.
        // The corresponding pin handoff must have exactly the same lifetime.
        tokio::spawn(async move {
            let mut held = pins.lock().await;
            let (spec, next) = tokio::task::spawn_blocking(move || {
                let next = [
                    &spec.bundle_cas_digest,
                    &spec.skills_manifest_cas_digest,
                    &spec.mcp_bindings_cas_digest,
                ]
                .into_iter()
                .map(|d| envelope::pin(&cas, d))
                .collect::<Result<Vec<_>>>()?;
                Ok::<_, anyhow::Error>((spec, next))
            })
            .await??;
            let swap = pool.swap_to_candidate(spec).await?;
            held.lkg = std::mem::replace(&mut held.active, next);
            Ok(swap)
        })
        .await?
    }

    pub async fn rollback_to_lkg(&self) -> Result<SwapOutcome> {
        let pool = self.pool.clone();
        let pins = self.pins.clone();
        tokio::spawn(async move {
            let mut held = pins.lock().await;
            let swap = pool.rollback_to_lkg().await?;
            held.active = std::mem::take(&mut held.lkg);
            Ok(swap)
        })
        .await?
    }

    pub async fn shutdown(&self) -> Result<Option<DrainOutcome>> {
        let mut pins = self.pins.lock().await;
        let outcome = self.pool.shutdown().await?;
        *pins = GenerationPins::default();
        Ok(outcome)
    }

    pub async fn turn(&self, turn: &Turn<'_>) -> Result<Receipt> {
        let digest = envelope::digest(turn)?;
        const MAX_HANDOFFS: usize = 3;
        let mut handoffs = 0;
        loop {
            let snapshot = {
                let mut home = self.home.lock();
                let auth = home
                    .admission
                    .authorize(turn.owner_scope, &turn.origin, now_ms())?;
                anyhow::ensure!(!home.resources_fenced, "reopen Home after K3 failure");
                let snapshot = envelope::snapshot(&home.writer, turn, auth)?;
                if let Some(receipt) = envelope::replay(&home.writer, turn, digest)? {
                    return Ok(receipt);
                }
                snapshot
            };
            let lease = self.pool.acquire()?;
            self.turns.fetch_add(1, Ordering::SeqCst);
            let _count = InFlight(&self.turns);
            let output = match self
                .executor
                .execute(lease.instance(), &snapshot, turn.op_id, &turn.input)
                .await
            {
                Ok(output) => output,
                Err(error) => {
                    // Only pure evaluation is repeatable. A rollback can reuse
                    // a digest and color, so compare exact launches.
                    let failed = lease.instance().launch_id;
                    drop(lease);
                    if handoffs == MAX_HANDOFFS
                        || !self
                            .pool
                            .acquire()
                            .is_ok_and(|active| active.instance().launch_id != failed)
                    {
                        return Err(error);
                    }
                    handoffs += 1;
                    continue;
                }
            };
            let mut home = self.home.lock();
            let admitted_now = now_ms();
            let auth = home
                .admission
                .authorize(turn.owner_scope, &turn.origin, admitted_now)?;
            // Another turn may have won while this Pack ran. Recheck before
            // validating its proposal against the now-current resource leases.
            if let Some(receipt) = envelope::replay(&home.writer, turn, digest)? {
                envelope::snapshot(&home.writer, turn, auth)?;
                return Ok(receipt);
            }
            return envelope::commit(
                &mut home,
                auth,
                turn,
                snapshot,
                output,
                digest,
                admitted_now,
            );
        }
    }
}
