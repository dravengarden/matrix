//! What a purge leaves of the key with which a session was created.
use std::collections::BTreeSet;

use anyhow::Result;

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    file_origin::has_table,
};

/// No digest has this form, so no request is the same as a purged one.
const PURGED: &str = "purged";

/// The key itself stays used, or a late retry would create the session again and send its
/// first prompt twice. The digests go: whoever guesses a short prompt could confirm it
/// with them. Repeating it changes nothing.
///
/// # Errors
/// When the row cannot be written.
pub fn forget<T: CoreTables>(tx: &CoreTx<'_, T>, session: &str) -> Result<()> {
    if has_table(tx, "core_birth_keys")? {
        tx.execute(
            "UPDATE core_birth_keys SET request=?1, decision=NULL, committed=1 \
             WHERE session_id=?2",
            [PURGED, session],
        )?;
    }
    Ok(())
}

/// The sessions whose keys still have digests.
///
/// # Errors
/// When the ledger cannot be read.
pub fn with_digests(db: &Connection) -> Result<BTreeSet<String>> {
    if !has_table(db, "core_birth_keys")? {
        return Ok(BTreeSet::new());
    }
    let mut query = db.prepare("SELECT session_id FROM core_birth_keys WHERE request<>?")?;
    let sessions = query.query_map([PURGED], |row| row.get(0))?;
    Ok(sessions.collect::<rusqlite::Result<_>>()?)
}
