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
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let home = home(dir);
    std::fs::create_dir_all(&home).unwrap();
    Ledger::start(HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap())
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
