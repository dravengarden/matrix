//! The end of a session, once a purge is decided.
use anyhow::{Result, ensure};
use rusqlite::params;

use super::{Tx, drop_item, item_ids};

/// Tables that have rows of a session only for as long as it exists.
const TABLES: [&str; 5] = [
    "core_session_prompts",
    "core_session_commands",
    "core_session_transfers",
    "core_session_leases",
    "core_session_notices",
];

/// Remove all rows of a session but the one that names its owner.
///
/// # Errors
/// When a row cannot be removed.
pub fn forget(tx: &Tx<'_>, session: &str) -> Result<()> {
    for item in item_ids(tx, session)? {
        drop_item(tx, session, &item)?;
    }
    for table in TABLES {
        tx.execute(
            &format!("DELETE FROM {table} WHERE session_id=?"),
            [session],
        )?;
    }
    Ok(())
}

/// Nobody has the session any more. Repeating it changes nothing.
///
/// # Errors
/// When another move of it has happened.
pub fn disown(tx: &Tx<'_>, session: &str, generation: u64) -> Result<()> {
    tx.execute(
        "DELETE FROM core_session_owners WHERE session_id=? AND owner='actor' AND generation=?",
        params![session, generation],
    )?;
    let left: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_session_owners WHERE session_id=?)",
        [session],
        |row| row.get(0),
    )?;
    ensure!(!left, "another move of this session has happened");
    Ok(())
}
