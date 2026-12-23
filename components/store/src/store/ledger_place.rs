//! Where a domain that moves into the Home ledger is, and its move.
//!
//! The ledger decides. The main Store keeps a note beside the Hub's settings,
//! so that a start without the ledger refuses to answer from the rows a move
//! left behind.
use std::{
    future::Future,
    path::Path,
    sync::{PoisonError, RwLock},
};

use anyhow::{Result, bail};
use rusqlite::OptionalExtension as _;
use tokio::task::spawn_blocking;

use super::{StorageBackend, Store, observed_sql as sql};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    ledger_format,
};

/// A domain whose tables include `core_<NAME>_moved(singleton, entries, at_ms)`,
/// which has its row once the ledger has the domain.
pub(super) trait Domain: CoreTables {
    /// For errors.
    const WHAT: &'static str;
    /// The note in the main Store.
    const NOTE: &'static str;
    const FORMAT: u32;
    type Rows: Send + 'static;

    fn read(store: &Store) -> impl Future<Output = Result<Self::Rows>> + Send;

    /// Store all rows and compare them with what was read. Returns how many.
    fn copy(tx: &CoreTx<'_, Self>, rows: Self::Rows) -> Result<usize>
    where
        Self: Sized;
}

#[derive(Clone, Default)]
enum Source<H> {
    #[default]
    Main,
    Home(H),
    Lost,
}

/// Set at a start, before the first request. `H` reaches the ledger.
pub(super) struct Place<H>(RwLock<Source<H>>);

impl<H> Default for Place<H> {
    fn default() -> Self {
        Self(RwLock::new(Source::Main))
    }
}

impl<H: Clone> Place<H> {
    fn set(&self, source: Source<H>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = source;
    }

    /// `None` for the main Store.
    ///
    /// # Errors
    /// When the domain has moved, and its ledger is not here.
    pub(super) fn home(&self) -> Result<Option<H>> {
        let source = self.0.read().unwrap_or_else(PoisonError::into_inner);
        match &*source {
            Source::Main => Ok(None),
            Source::Home(home) => Ok(Some(home.clone())),
            Source::Lost => bail!("this is in the Home, which is not here"),
        }
    }
}

/// The host's floor and the formats of this release, if both allow a move.
pub(super) type Switch<'a> = Option<(&'a Path, &'static [u32])>;

fn moved<D: Domain>(db: &Connection) -> Result<bool> {
    let query = format!("SELECT 1 FROM core_{}_moved", D::NAME);
    let row = db.query_row(&query, [], |_| Ok(())).optional()?;
    Ok(row.is_some())
}

impl Store {
    /// Whether this release and this host allow the move of `D`.
    pub(super) fn switch<D: Domain>(&self) -> Switch<'_> {
        let floor = self.portolan.preferences.floor()?;
        (ledger_format::WRITES.contains(&D::FORMAT)
            && ledger_format::reader_floor(floor) >= D::FORMAT)
            .then_some((floor, ledger_format::WRITES))
    }

    /// Find `D` at a start, and move it if `switch` allows it. If the ledger
    /// cannot tell, the domain is unavailable, never outdated.
    ///
    /// # Errors
    /// When either place cannot be read, or the move fails. A failed move
    /// leaves the domain where it was.
    pub(super) async fn connect_domain<D: Domain, H: Clone>(
        &self,
        place: &Place<H>,
        home: Option<(&Ledger, H)>,
        switch: Switch<'_>,
    ) -> Result<()> {
        // Closed until both places have answered.
        place.set(Source::Lost);
        let Some((ledger, home)) = home else {
            if !self.ledger_may_have(D::NOTE).await? {
                place.set(Source::Main);
            }
            return Ok(());
        };
        let tables = ledger.clone();
        spawn_blocking(move || tables.install_core::<D>()).await??;
        let read = async || {
            let ledger = ledger.clone();
            spawn_blocking(move || ledger.read(moved::<D>)).await?
        };
        let mut result = Ok(());
        if !read().await?
            && let Some((floor, writes)) = switch
        {
            result = self.move_domain::<D>(ledger, floor, writes).await;
        }
        let moved = read().await?;
        self.note_ledger_has(D::NOTE, moved).await?;
        place.set(if moved {
            Source::Home(home)
        } else {
            Source::Main
        });
        result
    }

    /// One ledger commit copies, compares and decides.
    async fn move_domain<D: Domain>(
        &self,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        let rows = D::read(self).await?;
        self.note_ledger_has(D::NOTE, true).await?;
        let (floor, now) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        let copied = ledger
            .core::<D, _>(WriteClass::Control, move |tx| {
                let copied = D::copy(tx, rows)?;
                tx.execute(
                    &format!("INSERT INTO core_{}_moved VALUES(1,?,?)", D::NAME),
                    [i64::try_from(copied)?, now],
                )?;
                ledger_format::mark_as(tx, &floor, D::FORMAT, writes)?;
                Ok(copied)
            })
            .await?;
        tracing::info!(copied, "{} moved into the Home ledger", D::WHAT);
        Ok(())
    }

    /// Whether the main Store has the note `key`.
    pub(super) async fn ledger_may_have(&self, key: &str) -> Result<bool> {
        const QUERY: &str = "SELECT EXISTS(SELECT 1 FROM settings WHERE key=$1)";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                let query = sql::query_scalar(QUERY).bind(key);
                query.fetch_one(&db.pool).await?
            }
            StorageBackend::Sqlite(db) => {
                let query = sql::query_scalar(QUERY).bind(key);
                query.fetch_one(&db.pool).await?
            }
        })
    }

    pub(super) async fn note_ledger_has(&self, key: &str, moved: bool) -> Result<()> {
        const FORGET: &str = "DELETE FROM settings WHERE key=$1";
        const NOTE: &str =
            "INSERT INTO settings(key,value) VALUES($1,'true') ON CONFLICT(key) DO NOTHING";
        let query = if moved { NOTE } else { FORGET };
        match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query(query).bind(key).execute(&db.pool).await?;
            }
            StorageBackend::Sqlite(db) => {
                sql::query(query).bind(key).execute(&db.pool).await?;
            }
        }
        Ok(())
    }
}
