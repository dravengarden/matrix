//! Offline transfer of plugin evidence. Only for a quiescent start, before any
//! lifecycle coordinator, convergence timer or session runs. No command handlers
//! are registered here. The release format gate keeps both transfers dark.
//!
//! A prepared generation witnesses a crash before import. A returned generation
//! remains after the last row leaves, so even an empty journal must match its
//! other half. Only the Home commit decides which copy is authoritative.
//!
//! Before enabling the reader, switch native_conversation_purges/queries.rs
//! to the authoritative uninstall journal. An open uninstall in the frozen
//! main copy would otherwise block purges even after Home closes it.
use std::{collections::BTreeMap, path::Path};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, params};
use tokio::task::spawn_blocking;

use super::{
    StorageBackend, Store,
    ledger_place::{Back, Domain, Place, Table, says},
    observed_sql as sql,
};
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger, LocalCas, WriteClass},
    ledger_format::{self, PLUGIN_JOURNALS},
    plugin_operation::{
        Operation,
        installation::{InstallOperation, InstallStagingResolutionReceipt},
        resolution::ResolutionReceipt,
    },
    telemetry_binding,
};

mod restore;
mod rows;
pub use restore::{Keep, RestoreState, acknowledge_restore, inspect_restore};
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
            generation TEXT NOT NULL DEFAULT '', digest TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_plugin_journals_pair(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            token TEXT NOT NULL CHECK(length(token)=32), previous TEXT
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
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.plugin_journals.place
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
        tx.execute("UPDATE core_plugin_journals_pair SET previous=token", [])?;
        checkpoint("inside the ledger commit")?;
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

// The shared move compares the generation while Home has the domain. Also
// pair the two files before the mark, so that a different, empty Home cannot
// settle a moving mark or make an old main copy usable after return.
const PAIR: &str = "plugin_journals_pair";

fn check_pair(db: &Connection, token: Option<&str>, marked: bool) -> Result<()> {
    let moved = says(db, "core_plugin_journals_moved")? == Some(true);
    if !moved {
        ensure!(
            says(db, "core_plugin_journals_rows")? != Some(true),
            "orphan journal rows"
        );
    }
    if says(db, "core_plugin_journals_pair")? != Some(true) {
        ensure!(
            !marked && !moved && token.is_none(),
            "missing plugin journal witness"
        );
        return Ok(());
    }
    let (current, previous): (String, Option<String>) = db.query_row(
        "SELECT token,previous FROM core_plugin_journals_pair",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        token == Some(&current) || (!marked && !moved && token == previous.as_deref()),
        "plugin journal witnesses disagree"
    );
    Ok(())
}

async fn start(store: &Store, ledger: &Ledger) -> Result<std::path::PathBuf> {
    ensure!(
        matches!(&store.backend, StorageBackend::Sqlite(_)),
        "only SQLite plugin journals move"
    );
    let token = store.mark(PAIR).await?;
    let marked = store.moved_mark::<Tables>().await?.is_some();
    let look = ledger.clone();
    let home = spawn_blocking(move || {
        look.read(|db| {
            let tx = db.unchecked_transaction()?;
            check_pair(&tx, token.as_deref(), marked)?;
            Ok(directory(&tx)?.to_owned())
        })
    })
    .await??;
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
    let _guard = store.plugin_journals.transfer.lock().await;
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
    let _guard = store.plugin_journals.transfer.lock().await;
    let home = start(store, ledger).await?;
    if store.stay::<Tables>().await?.home().is_some() {
        return Ok(());
    }
    Tables::read_main(store).await?;
    store
        .fence_moved::<Tables>(&NAMES, &["INSERT", "UPDATE", "DELETE"])
        .await?;
    checkpoint("after fences")?;
    let install = ledger.clone();
    spawn_blocking(move || install.install_core::<Tables>()).await??;
    let previous = store.mark(PAIR).await?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let prepared = token.clone();
    let floor_path = floor.to_owned();
    ledger
        .core::<Tables, _>(WriteClass::Control, move |tx| {
            ledger_format::mark_as(tx, &floor_path, PLUGIN_JOURNALS, writes)?;
            tx.execute(
                "INSERT OR REPLACE INTO core_plugin_journals_pair VALUES(1,?,?)",
                params![prepared, previous],
            )?;
            Ok(())
        })
        .await?;
    checkpoint("before pairing")?;
    store.set_mark(PAIR, Some(&token)).await?;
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
    let _guard = store.plugin_journals.transfer.lock().await;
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
                checkpoint("inside the ledger commit")
            }),
        )
        .await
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

fn checkpoint(_point: &str) -> Result<()> {
    #[cfg(test)]
    super::preferences::faults::hit(_point)?;
    Ok(())
}

#[cfg(test)]
mod tests;
