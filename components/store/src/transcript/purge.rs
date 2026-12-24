//! What the ledger does when a session was purged.

use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::sqlite::{self, TranscriptTables};
use crate::actor_ledger::{CoreTx, Ledger, WriteClass};

/// The most rows that one commit deletes, so that others can write in between.
const ROWS: i64 = 500;
/// About what such a commit writes: mostly pages that become free.
const BYTES: usize = 1 << 20;

/// Delete a session and its rows. The rows that a fork reads stay, and go with
/// the last such fork. A crash leaves a session that is deleted in part and
/// reads as unavailable. Repeating this goes on with it.
pub(super) async fn forget(ledger: Ledger, session_id: String) -> Result<()> {
    loop {
        let id = session_id.clone();
        let at_ms = chrono::Utc::now().timestamp_millis();
        let step = move |tx: &CoreTx<'_, TranscriptTables>| forget_some(tx, &id, at_ms, ROWS);
        if ledger
            .core(WriteClass::Background { bytes: BYTES }, step)
            .await?
        {
            return Ok(());
        }
    }
}

/// At most `limit` rows of it. `true` when nothing is left to do.
pub(super) fn forget_some(
    tx: &CoreTx<'_, TranscriptTables>,
    session_id: &str,
    at_ms: i64,
    limit: i64,
) -> Result<bool> {
    let importing: Option<bool> = tx
        .query_row(
            "SELECT importing FROM core_transcript_sessions WHERE session_id=?",
            [session_id],
            |row| row.get(0),
        )
        .optional()?;
    match importing {
        None => return Ok(true),
        // The session was purged before its transcript had moved.
        Some(true) => return sqlite::drop_import(tx, session_id, limit),
        Some(false) => {}
    }
    sqlite::forget_progress(tx, session_id)?;
    tx.execute(
        "UPDATE core_transcript_sessions SET deleted_at_ms=?2
         WHERE session_id=?1 AND deleted_at_ms IS NULL",
        params![session_id, at_ms],
    )?;
    if sqlite::drop_unread(tx, session_id, limit)? {
        sqlite::reclaim(tx, session_id)?;
        return Ok(true);
    }
    Ok(false)
}
