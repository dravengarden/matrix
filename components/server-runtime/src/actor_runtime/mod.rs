//! Actor ABI v1. Trusted ingress chooses scope, origin, epoch and time. A Pack
//! sees only its input and snapshot and can propose, never dispatch, effects.
//! Keep the Home writer exclusive and release its lock before every await.

mod admission;
mod driver;
mod effects;
mod envelope;
mod maintenance;
mod resources;
mod scheduler;
mod session;
#[cfg(test)]
pub(crate) mod tests;
mod turn;
#[cfg(target_os = "linux")]
mod workerd_executor;
#[cfg(target_os = "linux")]
pub use workerd_executor::{WorkerUnreachable, WorkerdActorPackExecutor};

pub use admission::TurnAdmission;
pub use effects::{BudgetSettlement, DispatchReceipt, RetryProof};
pub use envelope::ActorSnapshot;
pub use maintenance::MaintenanceReport;
pub use scheduler::{EffectHandler, EffectHandlers, EffectReply, EffectRequest, Reconciled};

use anyhow::Result;
use matrix_codeact_runtime::bluegreen_pool::{
    DrainOutcome, PoolBackend, PoolError, PoolGenerationSpec, PoolInstance, PoolSupervisor,
    SwapOutcome,
};
use matrix_server_auth::netmap::Netmap;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::actor_ledger::{
    DeliveryCounts, HomeWriter, LocalCas, ObjectRef, RecoveryEvidence, TransitionPriority,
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
    /// The Pack component that evaluates the turn. None names the first.
    pub component: Option<&'a str>,
    /// Only the driver runs turns that take a queued entry.
    pub delivery: Option<i64>,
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

#[derive(Debug, Serialize)]
pub struct ComponentDiagnostics {
    pub component_id: String,
    pub active_generation: Option<String>,
    pub lkg_generation: Option<String>,
    pub draining: bool,
}

/// Generation fields describe the first component.
#[derive(Debug)]
pub struct RuntimeDiagnostics {
    pub components: Vec<ComponentDiagnostics>,
    pub deliveries: DeliveryCounts,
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

struct InFlight(Arc<AtomicUsize>);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct GenerationPins {
    active: Vec<ObjectRef>,
    lkg: Vec<ObjectRef>,
}

/// One Pack component's pool. Each has its own generations and memory limit.
struct Slot<B> {
    component: String,
    pool: Arc<PoolSupervisor<B>>,
}

/// The component of a Home that was not told its name.
const UNNAMED_COMPONENT: &str = "default";

pub struct ActorRuntimeHost<B, E> {
    home: Arc<Mutex<Home>>,
    cas: Arc<LocalCas>,
    executor: E,
    /// Never empty. The first evaluates turns that name no component.
    slots: Vec<Slot<B>>,
    /// Changes whenever a commit can have queued input or an effect.
    committed: Arc<tokio::sync::watch::Sender<()>>,
    managed: bool,
    pins: Arc<tokio::sync::Mutex<GenerationPins>>,
    turns: Arc<AtomicUsize>,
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
        Self::from_pools(
            writer,
            admission,
            vec![(
                UNNAMED_COMPONENT.into(),
                PoolSupervisor::new(backend, max_memory_mb),
            )],
            executor,
            false,
        )
    }

    pub fn with_deploy_pool(
        writer: HomeWriter,
        admission: TurnAdmission,
        pool: &crate::deploy_activator::DeployPool<B>,
        executor: E,
    ) -> Self {
        let pools = vec![(UNNAMED_COMPONENT.into(), pool.supervisor())];
        Self::from_pools(writer, admission, pools, executor, true)
    }

    /// One pool per component. The first evaluates turns that name none.
    pub fn with_deploy_pools<'p>(
        writer: HomeWriter,
        admission: TurnAdmission,
        pools: impl IntoIterator<Item = (&'p str, &'p crate::deploy_activator::DeployPool<B>)>,
        executor: E,
    ) -> Self {
        let pools: Vec<_> = pools
            .into_iter()
            .map(|(component, pool)| (component.to_owned(), pool.supervisor()))
            .collect();
        assert!(!pools.is_empty(), "a managed Home needs a Pack component");
        Self::from_pools(writer, admission, pools, executor, true)
    }

    fn from_pools(
        writer: HomeWriter,
        admission: TurnAdmission,
        pools: Vec<(String, Arc<PoolSupervisor<B>>)>,
        executor: E,
        managed: bool,
    ) -> Self {
        Self {
            cas: Arc::new(writer.cas().clone()),
            home: Arc::new(Mutex::new(Home {
                writer,
                admission,
                resources_fenced: false,
            })),
            executor,
            slots: pools
                .into_iter()
                .map(|(component, pool)| Slot { component, pool })
                .collect(),
            committed: Arc::new(tokio::sync::watch::Sender::new(())),
            managed,
            pins: Arc::default(),
            turns: Arc::default(),
        }
    }

    pub fn cas(&self) -> &LocalCas {
        &self.cas
    }

    fn first(&self) -> &Slot<B> {
        &self.slots[0]
    }

    fn slot(&self, component: Option<&str>) -> Result<&Slot<B>> {
        match component {
            None => Ok(self.first()),
            Some(name) => self
                .slots
                .iter()
                .find(|slot| slot.component == name)
                .ok_or_else(|| PoolError::NoActiveGeneration.into()),
        }
    }

    /// The state `actor`'s last turn committed in `scope`. Blocking.
    pub fn actor_state(&self, actor: &str, scope: &str) -> Result<Option<Value>> {
        let checkpoints = self.home.lock().writer.checkpoints().clone();
        checkpoints.with_reader(|db| {
            let mut query =
                db.prepare("SELECT state FROM actors WHERE actor=?1 AND owner_scope=?2")?;
            let mut rows = query.query((actor, scope))?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let mut state: Value = serde_json::from_slice(&row.get::<_, Vec<u8>>(0)?)?;
            Ok(state.get_mut("state").map(Value::take))
        })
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
        let components: Vec<_> = self
            .slots
            .iter()
            .map(|slot| {
                let pool = slot.pool.diagnostics();
                ComponentDiagnostics {
                    component_id: slot.component.clone(),
                    active_generation: pool.active_generation_id,
                    lkg_generation: pool.lkg_generation_id,
                    draining: pool.draining,
                }
            })
            .collect();
        Ok(RuntimeDiagnostics {
            active_generation: components[0].active_generation.clone(),
            lkg_generation: components[0].lkg_generation.clone(),
            in_flight: self.turns.load(Ordering::SeqCst),
            draining: components[0].draining,
            components,
            deliveries: home.writer.delivery_counts()?,
            epoch: home.writer.epoch()?,
            wal_frames: checkpoints.status().total_frames,
            unsettled_effects,
        })
    }

    /// Apply a Cardea-authenticated map. Close the returned connections before
    /// serving more traffic. In-flight proposals must pass the new floor too.
    pub fn apply_authenticated(&self, map: Netmap) -> Result<Vec<String>> {
        self.apply_netmap_revocations(map, &now_ms)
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
        anyhow::ensure!(!self.managed, "use DeployActivator for managed pools");
        let cas = self.cas.clone();
        let pool = self.first().pool.clone();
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
        anyhow::ensure!(!self.managed, "use DeployActivator for managed pools");
        let pool = self.first().pool.clone();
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
        let drains = self.slots.iter().map(|slot| slot.pool.shutdown());
        let mut outcome = None;
        for drained in futures::future::join_all(drains).await {
            match drained? {
                Some(forced @ DrainOutcome::ForcedAfterTimeout { .. }) => outcome = Some(forced),
                drained => outcome = outcome.or(drained),
            }
        }
        *pins = GenerationPins::default();
        Ok(outcome)
    }
}
