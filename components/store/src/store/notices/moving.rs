//! The one commit that takes the notices to the Home ledger, with everything that
//! writes them: watches, tasks, calls with their approvals, and workflows.
use std::{path::Path, sync::Arc};

use anyhow::{Result, ensure};

use super::{
    ledger::{MOVES, NoticeTables},
    new_work::NewWork,
    start::{NoticeCommands, NoticeHold},
    watches::WatchTables,
};
use crate::{
    actor_ledger::{CoreTables, Ledger},
    ledger_format,
    store::{
        Store,
        ledger_place::{Domain, DomainPlace},
        managed_calls::{
            CallCommands, kind_table,
            ledger::{self as calls, CallTables},
        },
        tasks::{self, TaskCommands, TaskTables},
        workflows::ledger::{self as workflows, WorkflowTables},
    },
};

/// The five domains of the work.
pub(in crate::store) const WORK: [&str; 5] = [
    CallTables::NAME,
    TaskTables::NAME,
    WorkflowTables::NAME,
    WatchTables::NAME,
    NoticeTables::NAME,
];

/// The actors that have the work of the sessions once it has moved.
pub struct WorkCommands {
    pub calls: Arc<dyn CallCommands>,
    pub tasks: Arc<dyn TaskCommands>,
    pub notices: Arc<dyn NoticeCommands>,
    pub new: Arc<dyn NewWork>,
}

impl Store {
    /// Give all of them the open Home, and their actors with it. Then do what a
    /// crash left undone. Nothing moves, and nobody is told or prompted.
    ///
    /// # Errors
    /// When one is lost, or a Clear or purge cannot be finished yet. The others are
    /// connected.
    pub async fn connect_work(&self, ledger: &Ledger, commands: WorkCommands) -> Result<()> {
        self.moved.calls.connect(commands.calls);
        self.moved.task_commands.set(commands.tasks);
        self.moved.notices.connect(commands.notices);
        self.moved.new_work.set(commands.new);
        self.connect_notice_rows(ledger).await?;
        // Reconnect the queue on restart even when no move was requested.
        // Calls can retain their finished results while a choice is pending.
        if self.calls_have_moved().await?
            && let Some(home) = CallTables::place(self).looked()
            && let Err(error) = self.locate_outbox(&home, ledger).await
        {
            tracing::error!(%error, "call notifications are waiting for the outbox");
        }
        self.settle_moved_work().await
    }

    /// Find out where the notices are, and everything that writes them, before
    /// anything reads one. `home` is the state directory of the configured Home, and
    /// `floor` the host's record of its ledger reader floor. Nothing is sent.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_notices(&self, home: Option<&Path>, floor: Option<&Path>) -> Result<()> {
        let home = home.map(Path::to_owned);
        let ledger = self.moved.tasks.opened();
        if let Some(reason) = self.fit_together(&WORK, home.clone(), ledger).await? {
            self.close_domain::<CallTables>(reason).await;
            self.close_domain::<TaskTables>(reason).await;
            self.close_domain::<WorkflowTables>(reason).await;
            self.close_domain::<WatchTables>(reason).await;
            self.close_domain::<NoticeTables>(reason).await;
            return Ok(());
        }
        self.locate_new_domain::<CallTables>(home.clone(), floor)
            .await?;
        self.locate_new_domain::<TaskTables>(home.clone(), floor)
            .await?;
        self.locate_new_domain::<WorkflowTables>(home.clone(), floor)
            .await?;
        self.locate_new_domain::<WatchTables>(home.clone(), floor)
            .await?;
        self.locate_new_domain::<NoticeTables>(home, floor).await
    }

    /// Give those that are in the ledger the open Home. It moves nothing, and sends
    /// nothing. What an actor changes also needs its commands.
    ///
    /// # Errors
    /// When one is lost, or either place cannot be read. The others are connected.
    pub async fn connect_notice_rows(&self, ledger: &Ledger) -> Result<()> {
        let all = [
            self.connect_domain::<CallTables>(ledger).await,
            self.connect_domain::<TaskTables>(ledger).await,
            self.connect_domain::<WorkflowTables>(ledger).await,
            self.connect_domain::<WatchTables>(ledger).await,
            self.connect_domain::<NoticeTables>(ledger).await,
        ];
        all.into_iter().collect()
    }

    /// Whether the actors have the calls, and with them the approvals.
    ///
    /// # Errors
    /// When they are lost or cannot be read.
    pub async fn calls_have_moved(&self) -> Result<bool> {
        Ok(self.stay::<CallTables>().await?.home().is_some())
    }

    /// Where each of them is, as a person sees it.
    pub async fn notice_places(&self) -> [(&'static str, DomainPlace); 5] {
        [
            (CallTables::NAME, self.place_of::<CallTables>().await),
            (TaskTables::NAME, self.place_of::<TaskTables>().await),
            (
                WorkflowTables::NAME,
                self.place_of::<WorkflowTables>().await,
            ),
            (WatchTables::NAME, self.place_of::<WatchTables>().await),
            (NoticeTables::NAME, self.place_of::<NoticeTables>().await),
        ]
    }

    /// Move the notices and all that write them into the ledger of the open Home,
    /// each row as it is. Only if all of them are over, and no session holds or tells
    /// anything of them: see `nothing_is_open`. `hold` keeps this process from handing
    /// out or settling a notice meanwhile, and `calls_may_run` was not called yet: so
    /// all of them are only rows. Nothing is sent, started or asked. From the mark on, the
    /// main Store refuses every change of the old rows.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release writes all of these formats
    /// and this host allows it. When one row cannot be taken over as it is, none is.
    /// A failure leaves everything in the main Store.
    pub(in crate::store) async fn move_notices(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        let writes = self.moved.writes();
        self.move_notices_as(hold, home, ledger, floor, writes, true)
            .await
    }

    /// The move of a later release, which writes the formats. It takes calls, commands
    /// and workflows that are open too, as if their actors had begun them. An open notice
    /// or watch is refused here as well.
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
        self.move_notices_as(hold, home, ledger, floor, writes, false)
            .await
    }

    async fn move_notices_as(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
        only_finished: bool,
    ) -> Result<()> {
        let reads = ledger_format::reader_floor(floor);
        let allowed = |format| writes.contains(format) && reads >= *format;
        ensure!(
            ledger_format::NOTICE_WRITERS.iter().all(allowed),
            "rollback_release_unverified"
        );
        ensure!(hold.is_of(self), "the hold of another Store");
        // Keep placement fixed through the WORK commit. The per-domain
        // condition checks the same generation again inside that commit.
        self.locate_outbox(home, ledger)
            .await
            .map_err(|e| anyhow::anyhow!("outbox unavailable: {e:#}"))?;
        let outbox = self
            .stay::<crate::store::task_notifications::outbox::Outbox>()
            .await?;
        ensure!(outbox.home().is_some(), "move the outbox before WORK");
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
        if only_finished {
            self.is_quiet(ledger).await?;
        }
        // Before the marks, so that a refusal does not even hold anything up.
        CallTables::read_main(self).await?;
        TaskTables::read_main(self).await?;
        WorkflowTables::read_main(self).await?;
        WatchTables::read_main(self).await?;
        NoticeTables::read_main(self).await?;
        self.fence_all_deletions().await?;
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
        let last = only_finished.then(|| self.nothing_is_open());
        self.move_together(all, home, ledger, floor, writes, last)
            .await
    }

    /// See `fence_deletions`. Every table that has a row on either way.
    async fn fence_all_deletions(&self) -> Result<()> {
        self.fence_deletions::<CallTables>(&calls::FENCED).await?;
        self.fence_deletions::<TaskTables>(&tasks::FENCED).await?;
        self.fence_deletions::<WorkflowTables>(&workflows::FENCED)
            .await?;
        self.fence_deletions::<WatchTables>(&["peer_watches"])
            .await?;
        let notices = MOVES.map(|(kind, _)| kind_table(kind));
        self.fence_deletions::<NoticeTables>(&notices).await
    }

    /// Move all of it back into the main Store, while `hold` keeps this process from any
    /// work. Only if all of it is over, like the way there. The sessions stay with their
    /// actors. Nothing is sent, started or asked.
    ///
    /// # Errors
    /// When work is open, or the main Store does not have every row afterwards. A failure
    /// leaves everything in the ledger.
    pub(in crate::store) async fn return_work(
        &self,
        hold: &NoticeHold,
        ledger: &Ledger,
    ) -> Result<()> {
        ensure!(hold.is_of(self), "the hold of another Store");
        self.moved.calls.none_runs()?;
        // The order in which the rows are written: a notice names its work.
        let all = vec![
            self.go_back::<CallTables>().await?,
            self.go_back::<TaskTables>().await?,
            self.go_back::<WorkflowTables>().await?,
            self.go_back::<WatchTables>().await?,
            self.go_back::<NoticeTables>().await?,
        ];
        let look = ledger.clone();
        tokio::task::spawn_blocking(move || look.read(super::open::nothing_in_ledger)).await??;
        // The main Store may be one that another release prepared for the way there.
        self.fence_all_deletions().await?;
        let last = Box::new(super::open::nothing_in_ledger);
        self.return_together(all, ledger, last).await
    }
}

#[cfg(test)]
#[path = "moving_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "reads_tests.rs"]
mod reads_tests;
