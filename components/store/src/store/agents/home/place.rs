//! Where the catalog is, and the way there and back. The copy in the main
//! Store is described in `copy.rs`.
use super::{
    Reply, Write,
    rows::{CatalogTables, Domain, TABLES},
};
use crate::{
    actor_ledger::{Connection, CoreTx, Ledger},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{self, DomainPlace, Home, LedgerUnavailable, Place, Return, Stay},
    },
};
use anyhow::{Context as _, Result, ensure};
use std::{
    collections::BTreeSet,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};
use tokio::sync::{Mutex, MutexGuard};

type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

/// The owners' actors in the open Home.
pub trait CatalogCommands: Send + Sync {
    fn write(&self, owner: &str, write: Write) -> Answer<Reply>;
    /// The main Store has what this write owed it.
    fn settled(&self, owner: &str, write: &str) -> Answer<()>;
    /// Every write that this owner's actor has begun is over. One whose caller
    /// has gone still commits.
    fn finished(&self, owner: &str) -> Answer<()>;
}

#[derive(Default)]
pub(in crate::store) struct Catalog {
    place: Place<CatalogTables>,
    commands: OnceLock<Arc<dyn CatalogCommands>>,
    /// Since the last start the two were found to belong together.
    pub(super) checked: AtomicBool,
    /// They do not, see `restored.rs`.
    pub(super) differs: AtomicBool,
    /// During the way back: the main Store has the rows that go on, and this is what
    /// `catalog_difference` said of them.
    pub(super) keep_main: parking_lot::Mutex<Option<String>>,
    /// Held while a change is in one of the two databases and not in the
    /// other. Nothing else is waited for while it is held.
    pub(super) turn: Mutex<()>,
    /// The copy may lack a change that the ledger has.
    pub(super) behind: AtomicBool,
    /// Owners whose actor may still run a write that nobody waits for.
    pub(super) unfinished: parking_lot::Mutex<BTreeSet<String>>,
}

#[cfg(any(test, feature = "test-support"))]
impl Catalog {
    /// Whoever asked until now was right to use the main Store.
    pub(in crate::store) fn forget_early(&self) {
        self.place.order.forget();
    }
}

impl ledger_place::Domain for CatalogTables {
    const FORMAT: u32 = ledger_format::CATALOG_MOVE;
    const REPEATS: bool = true;
    const CHOICE: bool = true;
    type Rows = Domain;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.catalog.place
    }

    async fn read_main(store: &Store) -> Result<Domain> {
        store.main_catalog().await
    }

    fn read(db: &Connection) -> Result<Domain> {
        Domain::read(db)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Domain, at_ms: i64) -> Result<()> {
        rows.import(tx, at_ms)
    }
}

impl Return for CatalogTables {
    async fn write_main(store: &Store, rows: Domain) -> Result<()> {
        if store.moved.catalog.keep_main.lock().is_some() {
            return Ok(());
        }
        // The catalog is held alone here. A write that nobody waits for could
        // still reach the ledger after it was cleared.
        ensure!(
            !store.moved.catalog.behind.load(SeqCst),
            "a change of the catalog is not finished; try again"
        );
        store.put_main_catalog(&rows).await
    }

    async fn check_main(store: &Store, rows: Domain) -> Result<()> {
        let stored = store.main_catalog().await?;
        let chosen = store.moved.catalog.keep_main.lock().clone();
        let same = match chosen {
            Some(chosen) => Catalog::token(&stored, &rows)? == chosen,
            None => stored == rows,
        };
        ensure!(same, "the main Store has other Agents than a moment ago");
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        ensure!(
            super::rows::owed(tx)?.is_empty(),
            "the main Store lacks a change of the catalog"
        );
        Domain::clear(tx)
    }

    fn clear_refused(tx: &CoreTx<'_, Self>) -> Result<()> {
        super::rows::forget_owed(tx)?;
        Domain::clear(tx)
    }
}

/// The right to change the catalog, or to read its copy. The catalog does not
/// move meanwhile.
pub(in crate::store) struct Turn<'a> {
    catalog: &'a Catalog,
    /// Before a change: the newest number of the journal.
    journal: i64,
    _held: Option<MutexGuard<'a, ()>>,
    stay: Stay<'a>,
}

/// Until it ends well, the ledger may have a change that the copy lacks, or
/// get one from a write that still runs.
pub(super) struct Doubt<'a>(Option<(&'a Catalog, String)>);

impl Doubt<'_> {
    pub(super) fn end(mut self) {
        self.0 = None;
    }
}

impl Drop for Doubt<'_> {
    fn drop(&mut self) {
        if let Some((catalog, owner)) = self.0.take() {
            catalog.unfinished.lock().insert(owner);
            catalog.behind.store(true, SeqCst);
        }
    }
}

impl<'a> Turn<'a> {
    pub(in crate::store) fn home(&self) -> Option<&Arc<Home>> {
        self.stay.home()
    }

    pub(super) const fn journal(&self) -> i64 {
        self.journal
    }

    pub(super) fn doubt(&self, owner: &str) -> Doubt<'a> {
        Doubt(Some((self.catalog, owner.to_owned())))
    }

    pub(super) fn commands(&self) -> Result<&'a Arc<dyn CatalogCommands>> {
        let commands = self.catalog.commands.get();
        commands
            .ok_or_else(|| LedgerUnavailable::new::<CatalogTables>("the Home is not open").into())
    }
}

impl Store {
    /// Where the catalog is now. Hold it until the answer is complete, and do
    /// not ask again meanwhile: a move that waits would stop both.
    pub(in crate::store) async fn catalog_place(&self) -> Result<Stay<'_>> {
        let place = self.stay::<CatalogTables>().await?;
        match place.home() {
            Some(home) if !self.moved.catalog.checked.load(SeqCst) => {
                self.check_catalog(home).await?;
            }
            Some(_) => {}
            // Another process may have moved it.
            None => self.still_in_main::<CatalogTables>().await?,
        }
        Ok(place)
    }

    /// Before a statement of the main Store that joins the catalog. Hold it
    /// like `catalog_place`. The copy then has every change that was made
    /// before, also when only the ledger had it.
    ///
    /// # Errors
    /// When the catalog is unavailable, or its copy cannot be repaired.
    pub(in crate::store) async fn catalog_copy(&self) -> Result<Stay<'_>> {
        Ok(self.catalog_turn(false).await?.stay)
    }

    /// Before a transaction that changes the catalog, and until its commit.
    pub(in crate::store) async fn change_catalog(&self) -> Result<Turn<'_>> {
        let mut turn = self.catalog_turn(true).await?;
        if turn.home().is_some() {
            turn.commands()?;
            turn.journal = self.journal_end().await?;
        }
        Ok(turn)
    }

    async fn catalog_turn(&self, change: bool) -> Result<Turn<'_>> {
        let catalog = &self.moved.catalog;
        let stay = self.catalog_place().await?;
        let mut held = None;
        if let Some(home) = stay.home() {
            held = Some(catalog.turn.lock().await);
            if catalog.behind.load(SeqCst) {
                self.repair_catalog(home).await?;
            }
        }
        Ok(Turn {
            catalog,
            journal: 0,
            _held: held.filter(|_| change),
            stay,
        })
    }

    /// Bring the copy up to date with the ledger, with everything that a
    /// change of it also writes. The turn is held.
    pub(super) async fn repair_catalog(&self, home: &Arc<Home>) -> Result<()> {
        let catalog = &self.moved.catalog;
        catalog.behind.store(true, SeqCst);
        // The turn is held, so no owner is added meanwhile.
        let unfinished = catalog.unfinished.lock().clone();
        for owner in &unfinished {
            let commands = catalog.commands.get();
            let commands = commands.context("the Home is not open")?;
            commands.finished(owner).await?;
        }
        let (rows, owed, newest) = home
            .read::<CatalogTables, _>(|db| {
                Ok((
                    Domain::read(db)?,
                    super::rows::owed(db)?,
                    super::rows::newest(db)?,
                ))
            })
            .await?;
        self.repair_main_catalog(&rows, &owed, &newest).await?;
        catalog.unfinished.lock().clear();
        catalog.behind.store(false, SeqCst);
        if let Some(commands) = catalog.commands.get() {
            for (owner, write, _) in &owed {
                commands.settled(owner, write).await?;
            }
        }
        Ok(())
    }

    /// Whether the main Store says that the ledger has the catalog, before
    /// this process has looked.
    pub(in crate::store) async fn catalog_is_marked(&self) -> Result<bool> {
        Ok(self.place_of::<CatalogTables>().await == DomainPlace::Main
            && self.moved_mark::<CatalogTables>().await?.is_some())
    }

    /// Find out where the catalog is, before anything reads it. `home` is the
    /// state directory of the configured Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_catalog(&self, home: Option<PathBuf>) -> Result<()> {
        let marked = self.moved_mark::<CatalogTables>().await?.is_some();
        self.locate_domain::<CatalogTables>(home).await?;
        if self.place_of::<CatalogTables>().await == DomainPlace::Main {
            if marked {
                // The migration left it alone.
                self.index_catalog_rows().await?;
            }
            return Ok(());
        }
        self.moved.catalog.checked.store(false, SeqCst);
        self.moved.catalog.behind.store(true, SeqCst);
        if let Err(error) = self.catalog_copy().await {
            // Whoever needs the copy tries again, or is refused.
            tracing::error!(
                error = format!("{error:#}"),
                "the copy of the catalog is not up to date"
            );
        }
        Ok(())
    }

    pub async fn catalog_domain_place(&self) -> DomainPlace {
        self.place_of::<CatalogTables>().await
    }

    /// Give a catalog that is in the ledger the open Home and its owners'
    /// actors. Then do what the main Store does at each start: the rows that
    /// a new release brings.
    ///
    /// # Errors
    /// When the ledger cannot be read, or the copy cannot be repaired.
    pub async fn connect_catalog(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn CatalogCommands>,
    ) -> Result<()> {
        let catalog = &self.moved.catalog;
        let _ = catalog.commands.set(commands);
        self.connect_domain::<CatalogTables>(ledger).await?;
        // Only now does no other process write to the ledger.
        catalog.checked.store(false, SeqCst);
        if self.catalog_place().await?.home().is_none() {
            return Ok(());
        }
        catalog.behind.store(true, SeqCst);
        drop(self.catalog_copy().await?);
        self.index_catalog_rows().await?;
        self.follow_all_defaults().await
    }

    /// Move the catalog into the ledger.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow
    /// it. A failure leaves it in the main Store.
    pub async fn move_catalog(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.fence_catalog().await?;
        self.move_domain::<CatalogTables>(home, ledger, floor, ledger_format::WRITES)
            .await?;
        self.start_position().await;
        Ok(())
    }

    /// See `fence_moving`. PostgreSQL has none: no installation has its catalog
    /// moved, and Stage 11 ends it.
    pub(super) async fn fence_catalog(&self) -> Result<()> {
        if matches!(self.backend, StorageBackend::Postgres(_)) {
            return Ok(());
        }
        for table in &TABLES {
            for &kind in table.kinds() {
                self.fence_moving::<CatalogTables>(
                    &[&table.main(kind)],
                    &["INSERT", "UPDATE", "DELETE"],
                )
                .await?;
            }
        }
        Ok(())
    }

    /// Tell the copy at which write of the ledger it starts. Until it knows,
    /// it is only accepted while it equals the ledger.
    async fn start_position(&self) {
        self.moved.catalog.behind.store(true, SeqCst);
        if let Err(error) = self.catalog_copy().await {
            tracing::warn!(
                error = format!("{error:#}"),
                "the next use tells the copy of the catalog where it starts"
            );
        }
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_catalog`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_catalog_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.fence_catalog().await?;
        self.move_domain::<CatalogTables>(home, ledger, floor, &[ledger_format::CATALOG_MOVE])
            .await?;
        self.start_position().await;
        Ok(())
    }

    /// Move the catalog back into the main Store, with all changes since.
    ///
    /// # Errors
    /// A failure leaves it where the next start finds it.
    pub async fn return_catalog(&self, ledger: &Ledger) -> Result<()> {
        // The ledger forgets what it owes only once the main Store has it.
        self.moved.catalog.behind.store(true, SeqCst);
        drop(self.catalog_copy().await?);
        self.fence_catalog().await?;
        let back = self.return_domain::<CatalogTables>(ledger).await;
        if back.is_err() {
            // Somebody may have changed the copy.
            self.moved.catalog.behind.store(true, SeqCst);
        }
        back
    }
}
