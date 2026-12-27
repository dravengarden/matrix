//! An exclusive input boundary for one Pack. The caller owns commits and effects.
//! A stopped isolate never causes an input to be tried automatically.
mod contract;
mod plugins;
pub use plugins::{Catalog, Directory, Pinned};
mod runtime;
mod wire;

use actor_contract::Proposal;
use anyhow::{Context, Result, ensure};
use runtime::Isolate;
pub use runtime::Runtime;
use std::{collections::BTreeMap, time::Duration};
use tokio::time::timeout;

pub struct Pack {
    pub source: String,
    pub modules: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone)]
pub struct Sample {
    pub input: Vec<u8>,
    pub answer: Vec<u8>,
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub deadline: Duration,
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

struct Release {
    pack: Pack,
    samples: Vec<Sample>,
}

pub struct Host {
    runtime: Runtime,
    limits: Limits,
    active: Release,
    previous: Option<Release>,
    isolate: Option<Isolate>,
}

impl Host {
    pub async fn start(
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
            active: Release {
                pack,
                samples: samples.to_vec(),
            },
            previous: None,
            isolate: Some(isolate),
        })
    }

    pub async fn switch(&mut self, pack: Pack, samples: &[Sample]) -> Result<()> {
        let candidate = self.runtime.prepare(&pack, samples, self.limits).await?;
        let next = Release {
            pack,
            samples: samples.to_vec(),
        };
        self.previous = Some(std::mem::replace(&mut self.active, next));
        self.isolate = Some(candidate);
        Ok(())
    }

    pub async fn rollback(&mut self) -> Result<()> {
        let old = self.previous.as_mut().context("no previous Pack")?;
        let isolate = self
            .runtime
            .prepare(&old.pack, &old.samples, self.limits)
            .await?;
        std::mem::swap(&mut self.active, old);
        self.isolate = Some(isolate);
        Ok(())
    }

    /// Explicitly restart after cancellation or a transport failure. Only
    /// recorded fixtures are evaluated. No live input is replayed.
    pub async fn restart(&mut self) -> Result<()> {
        let candidate = self
            .runtime
            .prepare(&self.active.pack, &self.active.samples, self.limits)
            .await?;
        self.isolate = Some(candidate);
        Ok(())
    }

    pub async fn turn(&mut self, input: &[u8]) -> Result<Proposal> {
        check_input(input, self.limits)?;
        // Own the child across await. Cancellation or timeout drops and kills it.
        let mut isolate = self.isolate.take().context("Pack stopped")?;
        let bytes = timeout(
            self.limits.deadline,
            isolate.exchange("/transition", input, self.limits.bytes),
        )
        .await
        .context("Pack timeout")??;
        self.isolate = Some(isolate);
        self.runtime.answer(bytes)
    }
}

fn check_input(input: &[u8], limits: Limits) -> Result<()> {
    ensure!(input.len() <= limits.bytes, "oversized Pack input");
    contract::input(input)
}
