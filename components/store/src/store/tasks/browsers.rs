//! The standalone browsers that the actor `task:<browser>` keeps, and what
//! happens to one apart from any database. The statements in
//! `standalone_browsers.rs` do the same, and a test compares them.
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, Row, params};

use super::Tx;
use crate::{
    actor_ledger::Connection,
    store::standalone_browsers::{MAX_BROWSERS, RECEIPT_RETENTION_MS},
};

pub use crate::store::standalone_browsers::StandaloneBrowser as Browser;

/// What a change of the owner answered. The same request gets it again.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Receipt {
    pub owner: String,
    pub operation: String,
    pub request_hash: String,
    pub result: String,
    pub created_ms: i64,
}

impl Browser {
    /// A deletion or a Clear data request is not finished.
    #[must_use]
    pub const fn pending(&self) -> bool {
        self.deleting_ms.is_some() || self.pending_reset_request_id.is_some()
    }
}

fn browser(row: &Row<'_>) -> rusqlite::Result<(String, Browser)> {
    let text: String = row.get(1)?;
    let browser = serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, error.into())
    })?;
    Ok((row.get(0)?, browser))
}

pub(super) fn all(db: &Connection) -> Result<Vec<(String, Browser)>> {
    let mut query = db.prepare("SELECT owner,entry FROM core_tasks_browsers ORDER BY browser")?;
    let all = query.query_map([], browser)?;
    Ok(all.collect::<Result<_, _>>()?)
}

fn read_receipt(row: &Row<'_>) -> rusqlite::Result<Receipt> {
    Ok(Receipt {
        owner: row.get(0)?,
        operation: row.get(1)?,
        request_hash: row.get(2)?,
        result: row.get(3)?,
        created_ms: row.get(4)?,
    })
}

pub(super) fn receipts(db: &Connection) -> Result<Vec<Receipt>> {
    let mut query = db.prepare("SELECT * FROM core_tasks_receipts ORDER BY owner,operation")?;
    let all = query.query_map([], read_receipt)?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// The browser, if it is the owner's.
///
/// # Errors
/// When the ledger cannot be read.
pub fn one(db: &Connection, owner: &str, id: &str) -> Result<Option<Browser>> {
    let sql = "SELECT owner,entry FROM core_tasks_browsers WHERE browser=? AND owner=?";
    let found = db.query_row(sql, [id, owner], browser).optional()?;
    Ok(found.map(|(_, browser)| browser))
}

/// The browsers of an owner, in the order of their creation.
///
/// # Errors
/// When the ledger cannot be read.
pub fn of_owner(db: &Connection, owner: &str) -> Result<Vec<Browser>> {
    let mut query = db.prepare_cached(
        "SELECT owner,entry FROM core_tasks_browsers WHERE owner=? ORDER BY created_ms,browser",
    )?;
    let all = query.query_map([owner], browser)?;
    all.map(|found| Ok(found?.1)).collect()
}

fn keys(
    db: &Connection,
    which: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT owner,browser FROM core_tasks_browsers WHERE {which} ORDER BY owner,browser"
    ))?;
    let all = query.query_map(params, |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// The browsers of a Machine, each with its owner.
///
/// # Errors
/// When the ledger cannot be read.
pub fn on_machine(db: &Connection, machine: &str) -> Result<Vec<(String, String)>> {
    keys(db, "machine=?", [machine])
}

/// Those with a deletion or a Clear data request that is not finished.
///
/// # Errors
/// When the ledger cannot be read.
pub fn pending(db: &Connection) -> Result<Vec<(String, String)>> {
    keys(db, "pending", [])
}

/// # Errors
/// When the ledger cannot be read.
pub fn receipt(
    db: &Connection,
    owner: &str,
    operation: &str,
    now_ms: i64,
) -> Result<Option<Receipt>> {
    let sql = "SELECT * FROM core_tasks_receipts WHERE owner=? AND operation=? AND created_ms>=?";
    let oldest = now_ms.saturating_sub(RECEIPT_RETENTION_MS);
    let found = db.query_row(sql, params![owner, operation, oldest], read_receipt);
    Ok(found.optional()?)
}

/// # Errors
/// When the ledger cannot be read.
pub fn count(db: &Connection, owner: &str) -> Result<usize> {
    let sql = "SELECT count(*) FROM core_tasks_browsers WHERE owner=?";
    let count: i64 = db.query_row(sql, [owner], |row| row.get(0))?;
    Ok(usize::try_from(count)?)
}

/// Add a new browser.
///
/// # Errors
/// When the owner has too many.
pub fn create(tx: &Tx<'_>, owner: &str, browser: &Browser) -> Result<()> {
    insert(tx, owner, browser)?;
    ensure!(count(tx, owner)? <= MAX_BROWSERS, "browser_limit");
    Ok(())
}

pub(super) fn insert(tx: &Tx<'_>, owner: &str, browser: &Browser) -> Result<()> {
    tx.execute(
        "INSERT INTO core_tasks_browsers VALUES(?,?,?,?,?,?)",
        params![
            browser.browser_id,
            owner,
            browser.machine_id,
            browser.created_ms,
            browser.pending(),
            serde_json::to_string(browser)?
        ],
    )?;
    Ok(())
}

/// # Errors
/// When the owner has no such browser.
pub fn update(tx: &Tx<'_>, owner: &str, browser: &Browser) -> Result<()> {
    let changed = tx.execute(
        "UPDATE core_tasks_browsers SET pending=?3, entry=?4 WHERE browser=?1 AND owner=?2",
        params![
            browser.browser_id,
            owner,
            browser.pending(),
            serde_json::to_string(browser)?
        ],
    )?;
    ensure!(changed == 1, "no such browser");
    Ok(())
}

/// # Errors
/// When it cannot be deleted.
pub fn remove(tx: &Tx<'_>, owner: &str, id: &str) -> Result<()> {
    let sql = "DELETE FROM core_tasks_browsers WHERE browser=? AND owner=?";
    tx.execute(sql, [id, owner])?;
    Ok(())
}

/// Keep the answer to a request, and drop the owner's old ones.
///
/// # Errors
/// When the operation has an answer already.
pub fn answered(tx: &Tx<'_>, receipt: &Receipt) -> Result<()> {
    tx.execute(
        "DELETE FROM core_tasks_receipts WHERE owner=? AND created_ms<?",
        params![
            receipt.owner,
            receipt.created_ms.saturating_sub(RECEIPT_RETENTION_MS)
        ],
    )?;
    keep(tx, receipt)
}

pub(super) fn keep(tx: &Tx<'_>, receipt: &Receipt) -> Result<()> {
    tx.execute(
        "INSERT INTO core_tasks_receipts VALUES(?,?,?,?,?)",
        params![
            receipt.owner,
            receipt.operation,
            receipt.request_hash,
            receipt.result,
            receipt.created_ms
        ],
    )?;
    Ok(())
}
