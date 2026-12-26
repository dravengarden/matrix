//! Offline transfer of plugin evidence. Only for a quiescent start, before any
//! lifecycle coordinator, convergence timer or session runs. No command handlers
//! are registered here. The release format gate keeps both transfers dark.
//!
//! The shared move records a generation before marking Main and publishes
//! all evidence in one Home commit. Only the shared restore decision can
//! reopen journals whose copies disagree.
//!
//! Before enabling the reader, switch `native_conversation_purges/queries.rs`
//! to the authoritative uninstall journal. An open uninstall in the frozen
//! main copy would otherwise block purges even after Home closes it.
use std::{collections::BTreeMap, path::Path};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::Value;
use tokio::task::spawn_blocking;

use super::{
    StorageBackend, Store,
    ledger_place::{Back, Domain, Keep, Place, Settle, Table},
    observed_sql as sql,
};
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger, LocalCas},
    ledger_format::{self, PLUGIN_JOURNALS},
    plugin_operation::{
        Operation,
        installation::{InstallOperation, InstallStagingResolutionReceipt},
        resolution::ResolutionReceipt,
    },
    telemetry_binding,
};

mod rows;
use rows::{NAMES, Rows};

/// Evidence only. Looking up an ID never issues a permit or resumes an operation.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Journals {
    pub installs: BTreeMap<String, InstallOperation>,
    pub staging: BTreeMap<String, InstallStagingResolutionReceipt>,
    pub uninstalls: BTreeMap<String, Operation>,
    pub resolutions: BTreeMap<String, ResolutionReceipt>,
    pub binding: Option<telemetry_binding::Ledger>,
}

#[derive(Default)]
pub(super) struct Location {
    place: Place<Tables>,
    transfer: tokio::sync::Mutex<()>,
}

pub(super) struct Tables;

impl CoreTables for Tables {
    const NAME: &'static str = "plugin_journals";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_plugin_journals_rows(
            journal TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, object TEXT,
            PRIMARY KEY(journal,id)
        ) STRICT;
        CREATE TABLE core_plugin_journals_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL DEFAULT '', digest TEXT NOT NULL, restored INTEGER
        ) STRICT;
    "];
}

fn directory(db: &Connection) -> Result<&Path> {
    Path::new(db.path().context("missing Home file")?)
        .parent()
        .context("missing Home directory")
}

impl Domain for Tables {
    const FORMAT: u32 = PLUGIN_JOURNALS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &NAMES;
    const COPY_IN_DOUBT: bool = true;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.plugin_journals.place
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only SQLite plugin journals move")
        };
        let mut tx = sql::begin(&db.pool).await?;
        let rows = Rows::main(&mut tx).await?;
        sql::commit(tx).await?;
        rows.decode()?;
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Rows> {
        let digest: String =
            db.query_row("SELECT digest FROM core_plugin_journals_moved", [], |row| {
                row.get(0)
            })?;
        let rows = Rows::home(db, &LocalCas::reader(directory(db)?), &digest)?;
        rows.decode()?;
        Ok(rows)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, _: i64) -> Result<()> {
        let cas = LocalCas::reader(directory(tx)?);
        rows.write(tx, rows.stage_objects(&cas)?)?;
        #[cfg(test)]
        super::preferences::faults::hit("inside the ledger commit")?;
        tx.execute(
            "INSERT INTO core_plugin_journals_moved(singleton,digest) VALUES(1,?)",
            [rows.digest()?],
        )?;
        Ok(())
    }
}

impl Back for Tables {
    const TABLES: &'static [&'static str] =
        &["core_plugin_journals_rows", "core_plugin_journals_moved"];

    fn for_main(db: &Connection) -> Result<Rows> {
        Self::read(db)
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        Ok(rows.tables())
    }
}

fn release_objects(db: &Connection) -> Result<()> {
    let mut query =
        db.prepare("SELECT id FROM core_plugin_journals_rows WHERE object IS NOT NULL")?;
    let ids = query.query_map([], |row| row.get::<_, String>(0))?;
    for id in ids {
        CoreTx::<Tables>::release_in(db, &id?)?;
    }
    Ok(())
}

impl Settle for Tables {
    type With = ();
    const AFTER: &'static str = "Keep the selected evidence unchanged. Open operations stay open. No operation or session starts or resumes.";

    fn join(kept: Rows, _: Option<&Rows>, (): &()) -> Result<Rows> {
        // Only evidence is authoritative. No row grants permission to dispatch.
        // The shared decision saves both complete snapshots before either changes.
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        Value::Array(rows.describe(None))
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        Value::Array(
            sides
                .iter()
                .flat_map(|rows| rows.describe(Some(joined)))
                .collect(),
        )
    }

    fn change_main(
        _: &mut sqlx::SqliteConnection,
        _: &Rows,
    ) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Err(anyhow::anyhow!(
            "choosing Main must leave its plugin journals unchanged"
        )))
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        release_objects(tx)?;
        tx.execute("DELETE FROM core_plugin_journals_rows", [])?;
        tx.execute("DELETE FROM core_plugin_journals_moved", [])?;
        Ok(())
    }
}

impl Store {
    /// The common restore form, after a start has found a mismatch.
    pub async fn plugin_journals_doubt(&self) -> Result<Option<Value>> {
        let _guard = self.moved.plugin_journals.transfer.lock().await;
        self.doubt::<Tables>(&()).await
    }

    /// Choose only the exact evidence reviewed at an exclusive start.
    pub async fn settle_plugin_journals(&self, keep: Keep, accept: &str) -> Result<()> {
        let _guard = self.moved.plugin_journals.transfer.lock().await;
        self.settle::<Tables>(keep, accept, &()).await
    }
}

async fn start(store: &Store, ledger: &Ledger) -> Result<std::path::PathBuf> {
    ensure!(
        matches!(&store.backend, StorageBackend::Sqlite(_)),
        "only SQLite plugin journals move"
    );
    let look = ledger.clone();
    let home = spawn_blocking(move || look.read(|db| Ok(directory(db)?.to_owned()))).await??;
    store.locate_domain::<Tables>(Some(home.clone())).await?;
    store.connect_domain::<Tables>(ledger).await?;
    Ok(home)
}

/// Read the authoritative snapshot at an exclusive start. No operation
/// advances, even when its last process died halfway through.
///
/// # Errors
/// Any disagreement between the stores or invalid evidence refuses the start.
pub async fn read(store: &Store, ledger: &Ledger) -> Result<Journals> {
    let _guard = store.moved.plugin_journals.transfer.lock().await;
    start(store, ledger).await?;
    let place = store.stay::<Tables>().await?;
    if let Some(home) = place.home() {
        home.read::<Tables, _>(|db| Tables::read(db)?.decode())
            .await
    } else {
        let rows = Tables::read_main(store).await?;
        store.still_in_main::<Tables>().await?;
        rows.decode()
    }
}

/// Move at an exclusive start, with the lifecycle coordinators still stopped.
///
/// # Errors
/// Refused until a later release enables the writer and verifies its rollback floor.
pub async fn move_plugin_journals_to_home(
    store: &Store,
    ledger: &Ledger,
    floor: &Path,
) -> Result<()> {
    import(store, ledger, floor, ledger_format::WRITES).await
}

async fn import(
    store: &Store,
    ledger: &Ledger,
    floor: &Path,
    writes: &'static [u32],
) -> Result<()> {
    ensure!(
        writes.contains(&PLUGIN_JOURNALS) && ledger_format::reader_floor(floor) >= PLUGIN_JOURNALS,
        "rollback_release_unverified"
    );
    let _guard = store.moved.plugin_journals.transfer.lock().await;
    let home = start(store, ledger).await?;
    if store.stay::<Tables>().await?.home().is_some() {
        return Ok(());
    }
    store
        .move_domain::<Tables>(&home, ledger, floor, writes)
        .await
}

/// Give all five tables back at an exclusive start.
///
/// # Errors
/// Missing evidence or a changed generation refuses the transfer.
pub async fn return_to_main(store: &Store, ledger: &Ledger) -> Result<()> {
    export(store, ledger, ledger_format::WRITES).await
}

async fn export(store: &Store, ledger: &Ledger, writes: &[u32]) -> Result<()> {
    ensure!(
        writes.contains(&PLUGIN_JOURNALS),
        "rollback_release_unverified"
    );
    let _guard = store.moved.plugin_journals.transfer.lock().await;
    start(store, ledger).await?;
    if store.stay::<Tables>().await?.home().is_none() {
        return Ok(());
    }
    let back = store.go_back::<Tables>().await?;
    store
        .return_together(
            vec![back],
            ledger,
            Box::new(|db| {
                release_objects(db)?;
                #[cfg(test)]
                super::preferences::faults::hit("inside the ledger commit")?;
                Ok(())
            }),
        )
        .await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) async fn drill(
    store: &Store,
    ledger: &Ledger,
    floor: &Path,
    action: &str,
) -> Result<()> {
    match action {
        "forward" => import(store, ledger, floor, &[PLUGIN_JOURNALS]).await,
        "back" => export(store, ledger, &[PLUGIN_JOURNALS]).await,
        _ => Ok(()),
    }
}
