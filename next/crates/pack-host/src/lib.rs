//! All callers, including built-ins, must supply a checked plugin directory.
//! ```compile_fail
//! use pack_host::Host;
//! ```
//! ```compile_fail
//! use pack_host::Pack;
//! ```
//!
//! A bounded input boundary for one Pack. The caller owns commits and effects.
//! A stopped isolate never causes an input to be tried automatically.
mod contract;
mod lanes;
mod turn;
pub use lanes::Priority;
pub use turn::{Cause, Snapshot, TurnHost};
mod plugins;
pub use plugins::{Catalog, Directory, Pinned};
mod runtime;
mod wire;

use actor_contract::Proposal;
use anyhow::{Context, Result, ensure};
use runtime::Isolate;
pub use runtime::Runtime;
use std::sync::Mutex;
use std::{collections::BTreeMap, time::Duration};
use tokio::sync::Semaphore;

struct Pack {
    source: String,
    modules: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone)]
pub struct Sample {
    pub input: Vec<u8>,
    pub answer: Vec<u8>,
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub deadline: Duration,
    /// Answer budget. Inputs always reserve the full contract envelope.
    pub bytes: usize,
    pub memory_mb: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            deadline: Duration::from_secs(2),
            bytes: 1 << 20,
            memory_mb: 128,
        }
    }
}

/// Downcast the returned error to retain a bounded unrecognized answer.
/// Errors identify the field and rejected value. Treat them as private.
pub struct Rejected {
    pub answer: Vec<u8>,
    reason: anyhow::Error,
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pack answer refused: {}", self.reason)
    }
}
impl std::fmt::Debug for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for Rejected {}

const PARALLEL: usize = 2;
const WAITING: usize = 128;

struct Host {
    runtime: Runtime,
    limits: Limits,
    pack: Pack,
    samples: Vec<Sample>,
    admission: Semaphore,
    workers: Semaphore,
    idle: Mutex<Vec<Isolate>>,
}

impl Host {
    async fn start(
        runtime: Runtime,
        limits: Limits,
        pack: Pack,
        samples: &[Sample],
    ) -> Result<Self> {
        ensure!(
            (1..=3584).contains(&limits.memory_mb)
                && (1..=1 << 20).contains(&limits.bytes)
                && !limits.deadline.is_zero()
                && limits.deadline <= Duration::from_secs(10),
            "invalid limits"
        );
        let isolate = runtime.prepare(&pack, samples, limits).await?;
        Ok(Self {
            runtime,
            limits,
            pack,
            samples: samples.to_vec(),
            admission: Semaphore::new(PARALLEL + WAITING),
            workers: Semaphore::new(PARALLEL),
            idle: Mutex::new(vec![isolate]),
        })
    }

    async fn restart(&self) -> Result<()> {
        let _all = self
            .workers
            .try_acquire_many(PARALLEL as u32)
            .context("Pack busy")?;
        let candidate = self
            .runtime
            .prepare(&self.pack, &self.samples, self.limits)
            .await?;
        *self.idle.lock().unwrap() = vec![candidate];
        Ok(())
    }

    async fn checkout(
        &self,
    ) -> Result<(
        tokio::sync::SemaphorePermit<'_>,
        tokio::sync::SemaphorePermit<'_>,
        Isolate,
    )> {
        let place = self.admission.try_acquire().context("Pack queue full")?;
        let worker = self.workers.acquire().await?;
        // Each vacant slot gets one bounded preparation with recorded inputs.
        // A failed exchange drops its child. Never retry the live request.
        let idle = self.idle.lock().unwrap().pop();
        let isolate = match idle {
            Some(child) => child,
            None => {
                self.runtime
                    .prepare(&self.pack, &self.samples, self.limits)
                    .await?
            }
        };
        Ok((place, worker, isolate))
    }

    async fn turn(&self, input: &[u8]) -> turn::Evaluation<(String, Proposal)> {
        let unseen = |error| (Cause::NotEvaluated, error);
        let id = check_input(input).map_err(unseen)?;
        let (_place, _worker, mut isolate) = self.checkout().await.map_err(unseen)?;
        let _busy = clock::Clock::current().busy();
        let deadline = clock::Instant::now() + self.limits.deadline;
        let stream = clock::timeout_at(deadline, isolate.connect())
            .await
            .context("Pack connect timeout")
            .map_err(unseen)?
            .map_err(unseen)?;
        let failed = |error| (Cause::Failed, error);
        let bytes = clock::timeout_at(
            deadline,
            Isolate::send(stream, "/transition", input, self.limits.bytes),
        )
        .await
        .context("Pack timeout")
        .map_err(failed)?
        .map_err(failed)?;
        self.idle.lock().unwrap().push(isolate);
        let proposal = self
            .runtime
            .answer(bytes)
            .map_err(|e| (Cause::AnswerRefused, e))?;
        Ok((id, proposal))
    }
}

/// Validate compact input before accepting it. Returns the validated input ID.
pub fn check_input(input: &[u8]) -> Result<String> {
    ensure!(input.len() <= 1 << 20, "oversized Pack input");
    contract::input(input)
}
