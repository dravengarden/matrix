//! Maintenance belongs to the sole Home writer. Backup reads run on a
//! separate connection so a long VACUUM never holds the writer mutex.
use std::{sync::Arc, time::Duration};

use anyhow::{Result, ensure};
use tokio::{sync::watch, task::JoinHandle, time::MissedTickBehavior};

use super::ActorRuntimeHost;
use crate::actor_ledger::{BackupReader, Checkpoint, Pruned};

#[derive(Debug)]
pub struct MaintenanceReport {
    pub checkpoint: Checkpoint,
    pub pruned: Pruned,
    pub orphans_collected: usize,
}

impl<B, E> ActorRuntimeHost<B, E> {
    pub fn maintain(&self) -> Result<MaintenanceReport> {
        let mut home = self.home.lock();
        Ok(MaintenanceReport {
            pruned: home.writer.prune()?,
            checkpoint: home.writer.checkpoint()?,
            orphans_collected: home.writer.collect_orphans()?,
        })
    }

    /// Keep this guard through both vacuum_into and copying the referenced
    /// CAS bytes. Dropping it resumes ordinary background admission and GC.
    pub fn backup(&self) -> Result<BackupReader> {
        self.home.lock().writer.checkpoints().backup()
    }
}

impl<B: Send + Sync + 'static, E: Send + Sync + 'static> ActorRuntimeHost<B, E> {
    /// Run immediately and periodically. Sending true or closing the channel
    /// stops the loop after any current checkpoint and collection finish.
    pub fn spawn_maintenance_loop(
        self: Arc<Self>,
        interval: Duration,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<JoinHandle<()>> {
        ensure!(!interval.is_zero(), "maintenance interval must be positive");
        Ok(tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
            while !*shutdown_rx.borrow_and_update() {
                tokio::select! {
                    biased;
                    change = shutdown_rx.changed() => {
                        if change.is_err() { break; }
                    }
                    _ = tick.tick() => {
                        let host = self.clone();
                        match tokio::task::spawn_blocking(move || host.maintain()).await {
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => tracing::error!(%error, "Home maintenance failed"),
                            Err(error) => tracing::error!(%error, "Home maintenance task failed"),
                        }
                    }
                }
            }
        }))
    }
}
