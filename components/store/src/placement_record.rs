//! The project placement in the Home ledger: one record with the exact text of
//! `project-placement.json`. Its parser stays in the base crate.
use std::{path::Path, time::Duration};

use anyhow::{Context as _, Result, ensure};
use rusqlite::{OpenFlags, OptionalExtension as _, params};

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    ledger_format,
};

pub struct PlacementTables;

impl CoreTables for PlacementTables {
    const NAME: &'static str = "placement";
    const STEPS: &'static [&'static str] = &["
        -- Present once this ledger, and not the file, has the placement.
        CREATE TABLE core_placement_record(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            revision TEXT NOT NULL,
            -- NULL: nobody ever saved a placement, so there was no file.
            text BLOB,
            changed_at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub revision: String,
    /// `None`: nobody ever saved a placement.
    pub text: Option<Vec<u8>>,
}

/// The record, `None` if this ledger does not have the placement.
///
/// # Errors
/// When the ledger cannot be read.
pub fn read(db: &Connection) -> Result<Option<Record>> {
    let installed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='table' AND name='core_placement_record')",
        [],
        |row| row.get(0),
    )?;
    if !installed {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT revision,text FROM core_placement_record",
            [],
            |row| {
                Ok(Record {
                    revision: row.get(0)?,
                    text: row.get(1)?,
                })
            },
        )
        .optional()?)
}

/// `read` for the ledger under `home` before it is open. Creates nothing.
///
/// # Errors
/// When the ledger exists and cannot be read.
pub fn read_home(home: &Path) -> Result<Option<Record>> {
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    read(&db)
}

/// Take over the placement in one commit, once this release and this host
/// allow it. Blocking.
///
/// # Errors
/// `rollback_release_unverified` before that. After another error the caller
/// has to look, because the commit may have happened.
pub fn import(ledger: &Ledger, floor: &Path, record: Record) -> Result<()> {
    import_as(ledger, floor, record, ledger_format::WRITES)
}

/// `import` of a later release, which writes the format.
///
/// # Errors
/// Like `import`.
#[cfg(any(test, feature = "test-support"))]
pub fn import_for_test(ledger: &Ledger, floor: &Path, record: Record) -> Result<()> {
    import_as(ledger, floor, record, &[ledger_format::PLACEMENT])
}

fn import_as(ledger: &Ledger, floor: &Path, record: Record, writes: &'static [u32]) -> Result<()> {
    const FORMAT: u32 = ledger_format::PLACEMENT;
    ensure!(
        writes.contains(&FORMAT) && ledger_format::reader_floor(floor) >= FORMAT,
        "rollback_release_unverified"
    );
    ledger.install_core::<PlacementTables>()?;
    let floor = floor.to_owned();
    write(ledger, move |tx| {
        ensure!(read(tx)?.is_none(), "the ledger already has a placement");
        tx.execute(
            "INSERT INTO core_placement_record VALUES(1,?,?,?)",
            params![record.revision, record.text, now_ms()],
        )?;
        ensure!(
            read(tx)?.as_ref() == Some(&record),
            "the imported placement differs"
        );
        ledger_format::mark_as(tx, &floor, FORMAT, writes)
    })
}

/// Save an edit of the revision `expected`. Blocking.
///
/// # Errors
/// When another revision is stored. After another error the commit may have
/// happened.
pub fn replace(ledger: &Ledger, expected: &str, record: Record) -> Result<()> {
    let expected = expected.to_owned();
    write(ledger, move |tx| {
        let changed = tx.execute(
            "UPDATE core_placement_record SET revision=?,text=?,changed_at_ms=? WHERE revision=?",
            params![record.revision, record.text, now_ms(), expected],
        )?;
        ensure!(changed == 1, "the ledger has another placement");
        Ok(())
    })
}

/// Give the placement back, after its file was written. Blocking.
///
/// # Errors
/// When the ledger has another record. After another error the commit may have
/// happened.
pub fn give_back(ledger: &Ledger, record: Record) -> Result<()> {
    write(ledger, move |tx| {
        let stored = read(tx)?.context("the ledger has no placement")?;
        ensure!(stored == record, "the ledger has another placement");
        tx.execute("DELETE FROM core_placement_record", [])?;
        Ok(())
    })
}

fn write(
    ledger: &Ledger,
    change: impl FnOnce(&CoreTx<'_, PlacementTables>) -> Result<()> + Send + 'static,
) -> Result<()> {
    ledger.write(WriteClass::Control, |home| {
        home.core::<PlacementTables, ()>(change)
    })
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
