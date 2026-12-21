//! Blue/Green routing for frozen Actor Pack generations.
//!
//! The caller admits the exact Pack before a forward swap. Rollback can
//! select only the previous successful snapshot. Keep the lease for the
//! entire turn, including streaming, and shut down before dropping the pool.

mod command;
#[cfg(target_os = "linux")]
mod live;
#[cfg(target_os = "linux")]
pub use live::*;
#[cfg(test)]
mod tests;

pub use command::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio::time::timeout;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolColor {
    Blue,
    Green,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolError {
    InvalidDigest(&'static str),
    InvalidMemory,
    ForbiddenArgument,
    MultithreadedUnavailable,
    DuplicateGeneration,
    SpawnFailed(String),
    PreflightFailed(String),
    PreflightTimeout(Duration),
    AcceptanceFailed,
    NoActiveGeneration,
    NoRollbackTarget,
    Shutdown,
    SupervisorTaskFailed(String),
}

impl std::fmt::Display for PoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "workerd pool: {self:?}")
    }
}

impl std::error::Error for PoolError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainOutcome {
    Clean,
    ForcedAfterTimeout { remaining_leases: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapOutcome {
    pub active_color: PoolColor,
    pub generation_id: String,
    /// None on first activation.
    pub drain: Option<DrainOutcome>,
}

pub type RollbackOutcome = SwapOutcome;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromotionOutcome {
    Swap(Result<SwapOutcome, PoolError>),
    Rollback(Result<RollbackOutcome, PoolError>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolDiagnosticsSnapshot {
    pub active_color: Option<PoolColor>,
    pub active_generation_id: Option<String>,
    pub bundle_cas_digest: Option<String>,
    pub skills_manifest_cas_digest: Option<String>,
    pub mcp_bindings_cas_digest: Option<String>,
    pub active_leases: usize,
    pub draining: bool,
    pub lkg_generation_id: Option<String>,
    pub last_outcome: Option<PromotionOutcome>,
}

/// Unique within a supervisor even if rollback reuses a color and digest.
/// Route by launch_id so a timed-out lease cannot address a replacement.
#[derive(Debug)]
pub struct PoolInstance {
    pub launch_id: u64,
    pub color: PoolColor,
    pub generation: Arc<PoolGenerationSpec>,
}

/// A backend may serve multiple supervisors. No operation may block the async executor.
pub trait PoolBackend: MultithreadProbe + Send + Sync + 'static {
    /// Supply the verified frozen binary config. Enforce memory_mb
    /// even for workers with explicit limits that override workerd's default.
    fn spawn_candidate(
        &self,
        instance: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> impl Future<Output = Result<(), String>> + Send;

    /// Check the exact running candidate including threading and bindings.
    /// This future can be dropped at the preflight deadline.
    fn preflight_health(
        &self,
        instance: &PoolInstance,
    ) -> impl Future<Output = Result<(), String>> + Send;

    /// Backends without a liveness check must not allow duplicate launches.
    fn is_instance_alive(&self, _instance: &PoolInstance) -> impl Future<Output = bool> + Send {
        std::future::ready(true)
    }

    /// Return only once this launch is gone. Must tolerate partial or failed spawn.
    fn terminate_instance(&self, instance: &PoolInstance) -> impl Future<Output = ()> + Send;
}

struct SlotState {
    instance: PoolInstance,
    leases: AtomicUsize,
    idle: Notify,
}

impl SlotState {
    fn count(&self) -> usize {
        self.leases.load(Ordering::SeqCst)
    }

    async fn drain(&self, deadline: Duration) -> DrainOutcome {
        // Register before checking the count. A stale idle permit from
        // before retirement can wake us early, so always check again.
        let wait = async {
            loop {
                let idle = self.idle.notified();
                tokio::pin!(idle);
                idle.as_mut().enable();
                if self.count() == 0 {
                    return;
                }
                idle.await;
            }
        };
        if timeout(deadline, wait).await.is_err() {
            let remaining_leases = self.count();
            if remaining_leases != 0 {
                return DrainOutcome::ForcedAfterTimeout { remaining_leases };
            }
        }
        DrainOutcome::Clean
    }
}

#[must_use = "retain the lease until the turn finishes"]
pub struct InFlightLease(Arc<SlotState>);

impl InFlightLease {
    pub fn instance(&self) -> &PoolInstance {
        &self.0.instance
    }
}

impl Drop for InFlightLease {
    fn drop(&mut self) {
        if self.0.leases.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_one();
        }
    }
}

#[derive(Default)]
struct Routing {
    active: Option<Arc<SlotState>>,
    lkg_fallback_spec: Option<Arc<PoolGenerationSpec>>,
    draining: bool,
    shutdown: bool,
    last_outcome: Option<PromotionOutcome>,
}

enum Promotion {
    Forward(Arc<PoolGenerationSpec>),
    Rollback,
    Recover(Arc<PoolGenerationSpec>),
}

pub struct PoolSupervisor<B> {
    backend: B,
    max_memory_mb: u32,
    routing: Mutex<Routing>,
    // Own the launch sequence and both colors through candidate cleanup
    // or retired termination. Readers never take this lock.
    mutations: Arc<AsyncMutex<u64>>,
}

impl<B: PoolBackend> PoolSupervisor<B> {
    pub fn new(backend: B, max_memory_mb: u32) -> Arc<Self> {
        Arc::new(Self {
            backend,
            max_memory_mb,
            routing: Mutex::default(),
            mutations: Arc::default(),
        })
    }

    fn route(&self) -> MutexGuard<'_, Routing> {
        self.routing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn acquire(&self) -> Result<InFlightLease, PoolError> {
        let routing = self.route();
        if routing.shutdown {
            return Err(PoolError::Shutdown);
        }
        let slot = routing
            .active
            .as_ref()
            .ok_or(PoolError::NoActiveGeneration)?;
        // Count under the same short lock as the Arc swap. A drain can
        // never observe zero between selecting a slot and pinning it.
        slot.leases.fetch_add(1, Ordering::Relaxed);
        Ok(InFlightLease(slot.clone()))
    }

    pub async fn is_active_alive(&self) -> bool {
        let active = self.route().active.clone();
        match active {
            Some(slot) => self.backend.is_instance_alive(&slot.instance).await,
            None => false,
        }
    }

    pub fn diagnostics(&self) -> PoolDiagnosticsSnapshot {
        let routing = self.route();
        let active = routing.active.as_deref();
        let generation = active.map(|s| &s.instance.generation);
        PoolDiagnosticsSnapshot {
            active_color: active.map(|s| s.instance.color),
            active_generation_id: generation.map(|g| g.generation_id.clone()),
            bundle_cas_digest: generation.map(|g| g.bundle_cas_digest.clone()),
            skills_manifest_cas_digest: generation.map(|g| g.skills_manifest_cas_digest.clone()),
            mcp_bindings_cas_digest: generation.map(|g| g.mcp_bindings_cas_digest.clone()),
            active_leases: active.map_or(0, SlotState::count),
            draining: routing.draining,
            lkg_generation_id: routing
                .lkg_fallback_spec
                .as_ref()
                .map(|g| g.generation_id.clone()),
            last_outcome: routing.last_outcome.clone(),
        }
    }

    pub async fn swap_to_candidate(
        self: &Arc<Self>,
        spec: PoolGenerationSpec,
    ) -> Result<SwapOutcome, PoolError> {
        self.promote(Promotion::Forward(Arc::new(spec))).await
    }

    /// Blocking entry point for a host transaction on a Tokio blocking worker.
    /// The caller owns the transaction through cleanup, so acceptance can
    /// borrow its journal without moving it into a detached task. Readers
    /// keep using the old slot throughout preflight and durable acceptance.
    pub fn swap_to_candidate_with_accept(
        &self,
        spec: PoolGenerationSpec,
        accept: impl FnOnce() -> Result<(), PoolError>,
    ) -> Result<SwapOutcome, PoolError> {
        tokio::runtime::Handle::current().block_on(async {
            let mut sequence = self.mutations.lock().await;
            self.promote_locked(&mut sequence, Promotion::Forward(Arc::new(spec)), accept)
                .await
        })
    }

    /// Recover the exact release admitted by the host. A newly started pool
    /// may have no local fallback even though the host retained the release.
    pub fn rollback_to_lkg_with_accept(
        &self,
        spec: PoolGenerationSpec,
        accept: impl FnOnce() -> Result<(), PoolError>,
    ) -> Result<RollbackOutcome, PoolError> {
        tokio::runtime::Handle::current().block_on(async {
            let mut sequence = self.mutations.lock().await;
            self.promote_locked(&mut sequence, Promotion::Recover(Arc::new(spec)), accept)
                .await
        })
    }

    pub async fn rollback_to_lkg(self: &Arc<Self>) -> Result<RollbackOutcome, PoolError> {
        self.promote(Promotion::Rollback).await
    }

    async fn promote(self: &Arc<Self>, promotion: Promotion) -> Result<SwapOutcome, PoolError> {
        let mut sequence = self.mutations.clone().lock_owned().await;
        let pool = self.clone();
        // Once admitted, cleanup must survive cancellation of the caller.
        tokio::spawn(async move {
            pool.promote_locked(&mut sequence, promotion, || Ok(()))
                .await
        })
        .await
        .map_err(|error| PoolError::SupervisorTaskFailed(error.to_string()))?
    }

    async fn promote_locked(
        &self,
        sequence: &mut u64,
        promotion: Promotion,
        accept: impl FnOnce() -> Result<(), PoolError>,
    ) -> Result<SwapOutcome, PoolError> {
        *sequence += 1;
        let rollback = !matches!(promotion, Promotion::Forward(_));
        let result = self.activate(*sequence, promotion, accept).await;
        self.route().last_outcome = Some(if rollback {
            PromotionOutcome::Rollback(result.clone())
        } else {
            PromotionOutcome::Swap(result.clone())
        });
        result
    }

    async fn activate(
        &self,
        launch_id: u64,
        promotion: Promotion,
        accept: impl FnOnce() -> Result<(), PoolError>,
    ) -> Result<SwapOutcome, PoolError> {
        let is_rollback = !matches!(promotion, Promotion::Forward(_));
        let (generation, active) = {
            let routing = self.route();
            if routing.shutdown {
                return Err(PoolError::Shutdown);
            }
            let fallback = routing.lkg_fallback_spec.as_ref();
            let spec = match promotion {
                Promotion::Forward(spec) => spec,
                Promotion::Rollback => fallback.cloned().ok_or(PoolError::NoRollbackTarget)?,
                Promotion::Recover(admitted) => fallback
                    .filter(|local| **local == admitted)
                    .cloned()
                    .unwrap_or(admitted),
            };
            (spec, routing.active.clone())
        };
        let command = WorkerdCommandBuilder(&self.backend).build(&WorkerdLaunchConfig {
            generation: &generation,
            max_memory_mb: self.max_memory_mb,
        })?;
        let old = active.as_ref().map(|slot| &slot.instance);
        if let Some(old) = old
            && old.generation.generation_id == generation.generation_id
            && (!is_rollback || self.backend.is_instance_alive(old).await)
        {
            return Err(PoolError::DuplicateGeneration);
        }
        let reviving = old.is_some_and(|old| old.generation == generation);
        let color = match old {
            Some(old) if old.color == PoolColor::Blue => PoolColor::Green,
            _ => PoolColor::Blue,
        };
        let instance = PoolInstance {
            launch_id,
            color,
            generation: generation.clone(),
        };
        // Serialize mutations, but never hold the routing lock during I/O.
        // A rejected candidate has never served a lease or changed the LKG.
        if let Err(error) = self
            .prepare(&instance, &command)
            .await
            .and_then(|()| accept())
        {
            self.backend.terminate_instance(&instance).await;
            return Err(error);
        }
        let next = Arc::new(SlotState {
            instance,
            leases: AtomicUsize::new(0),
            idle: Notify::new(),
        });
        let (retired, previous_fallback) = {
            let mut routing = self.route();
            let retired = routing.active.replace(next);
            // Reviving the same generation does not consume its fallback.
            // A genuine rollback must not make its retired generation eligible.
            let previous_fallback = if reviving {
                None
            } else {
                routing.lkg_fallback_spec.take()
            };
            if !is_rollback {
                routing.lkg_fallback_spec = retired
                    .as_ref()
                    .map(|slot| slot.instance.generation.clone());
            }
            routing.draining = retired.is_some();
            (retired, previous_fallback)
        };
        // Dropping a large argument vector must not stall dispatch.
        drop(previous_fallback);
        let drain = match retired {
            Some(slot) => Some(self.retire(slot, generation.drain_timeout).await),
            None => None,
        };
        Ok(SwapOutcome {
            active_color: color,
            generation_id: generation.generation_id.clone(),
            drain,
        })
    }

    async fn prepare(
        &self,
        instance: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> Result<(), PoolError> {
        self.backend
            .spawn_candidate(instance, command)
            .await
            .map_err(PoolError::SpawnFailed)?;
        let limit = instance.generation.preflight_timeout;
        match timeout(limit, self.backend.preflight_health(instance)).await {
            Ok(result) => result.map_err(PoolError::PreflightFailed),
            Err(_) => Err(PoolError::PreflightTimeout(limit)),
        }
    }

    async fn retire(&self, slot: Arc<SlotState>, deadline: Duration) -> DrainOutcome {
        let outcome = slot.drain(deadline).await;
        self.backend.terminate_instance(&slot.instance).await;
        self.route().draining = false;
        outcome
    }

    /// Permanently close admission, draining the active slot at its own deadline.
    pub async fn shutdown(self: &Arc<Self>) -> Result<Option<DrainOutcome>, PoolError> {
        let guard = self.mutations.clone().lock_owned().await;
        let pool = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let slot = {
                let mut routing = pool.route();
                routing.shutdown = true;
                routing.lkg_fallback_spec = None;
                routing.draining = routing.active.is_some();
                routing.active.take()?
            };
            let deadline = slot.instance.generation.drain_timeout;
            Some(pool.retire(slot, deadline).await)
        })
        .await
        .map_err(|error| PoolError::SupervisorTaskFailed(error.to_string()))
    }
}
