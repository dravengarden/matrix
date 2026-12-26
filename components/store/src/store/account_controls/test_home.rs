//! Holds in a Home of a test. No release can move them yet.
use std::path::{Path, PathBuf};

use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    ledger_format::HOLDS,
    store::Store,
};

/// The state directory of the Home.
#[must_use]
pub fn home(dir: &Path) -> PathBuf {
    dir.join("holds-home")
}

/// The database of the ledger.
#[must_use]
pub fn database(dir: &Path) -> PathBuf {
    home(dir).join("home.sqlite3")
}

/// Open it, as a start does.
///
/// # Panics
/// When it cannot be opened.
#[must_use]
pub fn open(dir: &Path) -> Ledger {
    let home = home(dir);
    std::fs::create_dir_all(&home).unwrap();
    open_at(&home)
}

fn open_at(home: &Path) -> Ledger {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    Ledger::start(HomeWriter::open(home, 10, 1 << 20, Startup::Live, evidence).unwrap())
}

/// The record of a host that only activates releases with this reader.
///
/// # Panics
/// When it cannot be written.
#[must_use]
pub fn floor(dir: &Path, reader: u32) -> PathBuf {
    let path = dir.join("holds-floor.json");
    let text = serde_json::json!({"schema": 1, "readerSchema": reader}).to_string();
    std::fs::write(&path, text).unwrap();
    path
}

/// # Errors
/// When the move fails.
pub async fn move_out(store: &Store, ledger: &Ledger, dir: &Path) -> anyhow::Result<()> {
    let floor = floor(dir, HOLDS);
    store.move_holds(&home(dir), ledger, &floor).await
}

/// Run a statement about the old tables on those of the ledger.
///
/// # Panics
/// When it fails.
pub fn execute(dir: &Path, statement: &str) {
    let statement = statement
        .replace("provider_account_unobserved_files", "core_holds_unobserved")
        .replace("provider_account_", "core_holds_");
    let db = rusqlite::Connection::open(database(dir)).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute_batch(&statement).unwrap();
}

/// A ledger that can be read, and in which no move left anything.
///
/// # Panics
/// When it cannot be created.
pub fn empty_ledger(home: &Path) {
    drop(open_at(home));
}

/// Make the main Store in `dir` one that knows of no move, like a copy from before it:
/// neither the mark nor the guards.
///
/// # Panics
/// When it cannot be changed.
pub fn forget_the_move(dir: &Path) {
    let file = ["matrix.sqlite", "main.sqlite3"].map(|name| dir.join(name));
    let file = file.iter().find(|file| file.exists()).unwrap();
    let db = rusqlite::Connection::open(file).unwrap();
    let guards = "SELECT name FROM sqlite_schema WHERE type='trigger' \
        AND name GLOB 'provider_account_*_moved_*'";
    let mut guards = db.prepare(guards).unwrap();
    let names = guards.query_map([], |row| row.get::<_, String>(0)).unwrap();
    let names: Vec<_> = names.map(Result::unwrap).collect();
    assert_eq!(names.len(), 12);
    for name in names {
        db.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    let marks = "DELETE FROM agent_api_operations \
        WHERE owner_user_id='matrix.moved' AND operation_id='holds'";
    assert_eq!(db.execute(marks, []).unwrap(), 1);
}
