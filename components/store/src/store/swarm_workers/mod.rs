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
mod history;
mod recovery;
mod restore;
mod rows;
mod rules;
#[cfg(test)]
mod tests;

pub use history::RecoveredText;
pub use rules::Capacity;
pub use rules::{Cancellation, Delivery};

// Release blocker. These tables hold every durable subagent. Before assigning a
// released format, route start, new turn, running, stopping (one and all),
// confirmed kill, failed, Clear and notice withdrawal through Home. Confirmed
// kill must also retire detached cleanup obligations. Wire proven non-delivery
// to atomic queue repair, and trusted late echoes to both uncertainty reasons.
// Admission must use the unique parent/operation, child and worker/operation
// indexes. Route capacity and revocation through this view before fencing Main.
// No move before session settlement and its purge support are on main.
const _: () = assert!(
    ledger_format::SWARM_WORKERS >= ledger_format::PROVISIONAL,
    "finish the durable worker lifecycle before releasing Swarm worker storage"
);

pub(super) struct Workers;

/// A consistent view of workers. Keep admission and revocation under the caller's
/// existing locks, including while reading this view.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct WorkersView {
    sessions: Vec<Session>,
    turns: Vec<Turn>,
    notices: Vec<Notice>,
    // Cleanup only. No parent FK, dispatch, prompt or replayable turn.
    detached: Vec<Session>,
    history: std::collections::BTreeSet<RecoveredText>,
}

impl Store {
    async fn worker_place(&self) -> Result<Stay<'_>> {
        ensure!(
            matches!(self.backend, StorageBackend::Sqlite(_)),
            "workers require SQLite"
        );
        let stay = self.stay::<Workers>().await?;
        if stay.home().is_none() {
            self.still_in_main::<Workers>().await?;
        }
        Ok(stay)
    }

    /// Locate the rows before attaching a writer.
    /// # Errors
    /// Missing, unreadable or contradictory move evidence.
    pub async fn locate_swarm_workers(&self, home: Option<PathBuf>) -> Result<()> {
        rows::prepare(self).await?;
        self.locate_domain::<Workers>(home).await?;
        self.worker_place().await?;
        Ok(())
    }

    /// # Errors
    /// The open ledger must agree with the located generation.
    pub async fn connect_swarm_workers(&self, ledger: &Ledger) -> Result<()> {
        self.connect_domain::<Workers>(ledger).await
    }

    /// # Errors
    /// A release must read and write the format before moving any rows.
    pub async fn move_swarm_workers(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_domain::<Workers>(home, ledger, floor, ledger_format::WRITES)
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
