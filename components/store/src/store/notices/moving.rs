//! The one commit that takes the notices to the Home ledger, with everything that
//! writes them: watches, tasks, calls with their approvals, and workflows.
use std::path::Path;

use anyhow::{Result, ensure};

use super::{
    ledger::{MOVES, NoticeTables},
    start::NoticeHold,
    watches::WatchTables,
};
use crate::{
    actor_ledger::Ledger,
    ledger_format,
    store::{
        Store,
        ledger_place::Domain,
        managed_calls::{
            kind_table,
            ledger::{self as calls, CallTables},
        },
        tasks::{self, TaskTables},
        workflows::ledger::{self as workflows, WorkflowTables},
    },
};

impl Store {
    /// Move the notices and all that write them into the ledger of the open Home,
    /// each row as it is, also the open ones. `hold` keeps this process from handing
    /// out or settling a notice meanwhile, and `calls_may_run` was not called yet: so
    /// all of them are only rows. Nothing is sent, started or asked. The recovery of
    /// this start goes on with what it finds in the ledger. From the mark on, the main
    /// Store refuses every change of the old rows.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release writes all of these formats
    /// and this host allows it. When one row cannot be taken over as it is, none is.
    /// A failure leaves everything in the main Store.
    pub async fn move_notices(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_notices_as(hold, home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the formats.
    ///
    /// # Errors
    /// Like `move_notices`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_notices_for_test(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        let writes = ledger_format::NOTICE_WRITERS;
        self.move_notices_as(hold, home, ledger, floor, writes)
            .await
    }

    async fn move_notices_as(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        let reads = ledger_format::reader_floor(floor);
        let allowed = |format| writes.contains(format) && reads >= *format;
        ensure!(
            ledger_format::NOTICE_WRITERS.iter().all(allowed),
            "rollback_release_unverified"
        );
        ensure!(hold.is_of(self), "the hold of another Store");
        let there = [
            self.stay::<CallTables>().await?.home().is_some(),
            self.stay::<TaskTables>().await?.home().is_some(),
            self.stay::<WorkflowTables>().await?.home().is_some(),
            self.stay::<WatchTables>().await?.home().is_some(),
            self.stay::<NoticeTables>().await?.home().is_some(),
        ];
        if there == [true; 5] {
            return Ok(());
        }
        ensure!(there == [false; 5], "only some of them are in the ledger");
        self.moved.calls.none_runs()?;
        // Before the marks, so that a refusal does not even hold anything up.
        CallTables::read_main(self).await?;
        TaskTables::read_main(self).await?;
        WorkflowTables::read_main(self).await?;
        WatchTables::read_main(self).await?;
        NoticeTables::read_main(self).await?;
        let changes = ["INSERT", "UPDATE"];
        self.fence_moved::<CallTables>(&calls::FENCED, &changes)
            .await?;
        self.fence_moved::<TaskTables>(&tasks::FENCED, &changes)
            .await?;
        self.fence_moved::<WorkflowTables>(&workflows::FENCED, &changes)
            .await?;
        self.fence_moved::<WatchTables>(&["peer_watches"], &changes)
            .await?;
        let notices = MOVES.map(|(kind, _)| kind_table(kind));
        self.fence_moved::<NoticeTables>(&notices, &changes).await?;
        // Whoever writes a notice asks for its own place first.
        let all = [
            self.leave::<CallTables>(ledger).await?,
            self.leave::<TaskTables>(ledger).await?,
            self.leave::<WorkflowTables>(ledger).await?,
            self.leave::<WatchTables>(ledger).await?,
            self.leave::<NoticeTables>(ledger).await?,
        ];
        let all: Vec<_> = all.into_iter().flatten().collect();
        ensure!(all.len() == 5, "only some of them are in the ledger");
        self.move_together(all, home, ledger, floor, writes).await
    }
}

#[cfg(test)]
#[path = "moving_tests.rs"]
mod tests;
