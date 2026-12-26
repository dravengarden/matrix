//! Durable Swarm workers. No live caller or release writer yet.
use std::path::{Path, PathBuf};

use super::{
    NoticeDeliveryState, StorageBackend, Store,
    ledger_place::{Back, Domain, Place, Stay, Table},
    observed_sql as sql,
    subagents::{
        SubagentNoticeRecord as Notice, SubagentSessionRecord as Session, SubagentStopTarget,
        SubagentTurnRecord as Turn, cancel_command_id,
    },
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
};
use anyhow::{Context as _, Result, ensure};

mod changes;
mod rows;
mod rules;
#[cfg(test)]
mod tests;

pub use rules::Capacity;
pub use rules::{Cancellation, Delivery};

pub(super) struct Workers;

/// A consistent view of workers. Keep admission and revocation under the caller's
/// existing locks, including while reading this view.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkersView {
    sessions: Vec<Session>,
    turns: Vec<Turn>,
    notices: Vec<Notice>,
}

impl Store {
    // Shared settle and purge registration belongs here when available. Until
    // then no caller may choose a copy or work through mismatched generations.
    async fn worker_place(&self) -> Result<Stay<'_>> {
        ensure!(
            matches!(self.backend, StorageBackend::Sqlite(_)),
            "workers require SQLite"
        );
        let stay = self.stay::<Workers>().await?;
        if let Some(home) = stay.home() {
            ensure!(
                self.is_of_last_move::<Workers>(home).await?,
                "wrong Swarm worker generation"
            );
        } else {
            self.still_in_main::<Workers>().await?;
        }
        Ok(stay)
    }

    /// Locate the rows before attaching a writer.
    /// # Errors
    /// Missing, unreadable or contradictory move evidence.
    pub async fn locate_swarm_workers(&self, home: Option<PathBuf>) -> Result<()> {
        self.locate_domain::<Workers>(home).await?;
        self.worker_place().await?;
        Ok(())
    }

    /// # Errors
    /// The open ledger must agree with the located generation.
    pub async fn connect_swarm_workers(&self, ledger: &Ledger) -> Result<()> {
        self.worker_place().await?;
        self.connect_domain::<Workers>(ledger).await?;
        self.worker_place().await?;
        Ok(())
    }

    /// # Errors
    /// A release must read and write the format before moving any rows.
    pub async fn move_swarm_workers(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_workers(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    async fn move_workers(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&Workers::FORMAT)
                && ledger_format::reader_floor(floor) >= Workers::FORMAT,
            "rollback_release_unverified"
        );
        self.worker_place().await?;
        self.fence_moved::<Workers>(&rows::MAIN, &["INSERT", "UPDATE", "DELETE"])
            .await?;
        self.move_domain::<Workers>(home, ledger, floor, writes)
            .await
    }

    /// # Errors
    /// Only return from the attached Home, with all identities intact.
    pub async fn return_swarm_workers(&self) -> Result<()> {
        ensure!(
            self.worker_place().await?.home().is_some(),
            "workers are in main"
        );
        let ledger = Workers::place(self)
            .opened()
            .context("worker ledger not open")?;
        let back = self.go_back::<Workers>().await?;
        self.return_together(vec![back], &ledger, Box::new(|_| Ok(())))
            .await
    }

    /// # Errors
    /// No fallback to stale rows when the ledger is unavailable.
    pub async fn swarm_workers(&self) -> Result<WorkersView> {
        let place = self.worker_place().await?;
        if let Some(home) = place.home() {
            home.read::<Workers, _>(Workers::read).await
        } else {
            let view = Workers::read_main(self).await?;
            self.still_in_main::<Workers>().await?;
            Ok(view)
        }
    }
}
