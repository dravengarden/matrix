//! Tables and columns that another crate fills, but that a deletion or the return check
//! has to know here.
use anyhow::Result;
use rusqlite::Transaction;

pub const LOGIN: &str = include_str!("tables/login.sql");
pub const RESETS: &str = include_str!("tables/resets.sql");
pub const EXTENSIONS: &str = "CREATE TABLE IF NOT EXISTS service_extension_operations(
    id TEXT PRIMARY KEY, machine TEXT NOT NULL, plugin TEXT NOT NULL, kind TEXT NOT NULL,
    version TEXT NOT NULL, digest TEXT NOT NULL, started INTEGER NOT NULL,
    completed INTEGER, receipt TEXT) STRICT";
pub const ROUTES: &str = "CREATE TABLE IF NOT EXISTS service_routes(
                scope TEXT PRIMARY KEY,provider TEXT NOT NULL,account TEXT NOT NULL UNIQUE,machine TEXT NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS service_identity(
                id INTEGER PRIMARY KEY,service TEXT NOT NULL,original TEXT NOT NULL
             ) STRICT;";

pub const UPGRADES: &str = "CREATE TABLE service_workspace_upgrade(done INTEGER) STRICT";

/// A row without a session is an erase, open until it has the time of the first
/// one that was done. It holds hashes only. The place
/// is the store beside this service. A copy of the ledger that was brought back
/// names another one, so it erases nothing by itself.
pub const READER_SENT: &str = "CREATE TABLE IF NOT EXISTS reader_sent(
  id INTEGER PRIMARY KEY,person TEXT NOT NULL,library TEXT NOT NULL,place TEXT NOT NULL,
  session TEXT,pin TEXT,erased INTEGER,UNIQUE(person,library,place)) STRICT;";

pub fn install_reader(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS reader_settings(
      owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,prefs BLOB NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS reader_receipts(
      owner TEXT NOT NULL,operation TEXT NOT NULL,digest TEXT NOT NULL,PRIMARY KEY(owner,operation)) STRICT;
      CREATE TABLE IF NOT EXISTS reader_dataset(id TEXT PRIMARY KEY) STRICT;
      INSERT INTO reader_dataset SELECT lower(hex(randomblob(16))) WHERE NOT EXISTS(SELECT 1 FROM reader_dataset);",
    )?;
    tx.execute_batch(READER_SENT)?;
    Ok(())
}

pub fn has(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)";
    Ok(tx.query_row(sql, [table], |r| r.get(0))?)
}

/// The deleted session's name goes. What was sent stays known until it is gone.
pub fn forget_session(tx: &Transaction<'_>, session: &str) -> Result<()> {
    if has(tx, "reader_sent")? {
        tx.execute(
            "UPDATE reader_sent SET session=NULL,pin=NULL WHERE session=?",
            [session],
        )?;
    }
    Ok(())
}

/// The same for one pinned document. Its session and the others stay.
pub fn forget_pin(tx: &Transaction<'_>, pin: &str) -> Result<()> {
    if has(tx, "reader_sent")? {
        tx.execute(
            "UPDATE reader_sent SET session=NULL,pin=NULL WHERE pin=?",
            [pin],
        )?;
    }
    Ok(())
}

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Binding {
    pub machine: String,
    pub provider: String,
    pub account_id: machine_wire::ProviderAccountId,
    #[serde(default)]
    pub adopted: bool,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
    pub fingerprint: String,
}
impl Binding {
    // Package versions can change while an existing login stays in use.
    pub fn same_shared_account(&self, b: &Self) -> bool {
        self.machine == b.machine && self.same_provider_account(b)
    }

    pub fn same_provider_account(&self, b: &Self) -> bool {
        self.provider == b.provider && self.account_id == b.account_id && self.method == b.method
    }

    pub fn automation_subscription(&self) -> bool {
        self.provider == "codex" && self.method == "chatgpt-subscription"
    }
}
