//! The open work of a purged session in a ledger from before the purge. The purge was
//! decided when the session was at rest, so all of it is over, whatever became of it.
use anyhow::Result;
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::{ACTOR, Tx};
use crate::{
    file_origin::has_table,
    session_rows,
    store::library::{documents, rows::LibraryTables},
};

/// End the actor and the moves of drafts, and send nothing. Returns every text that
/// somebody may still look for.
pub(super) fn close(tx: &Tx<'_>, session: &str, now_ms: i64) -> Result<Value> {
    let actor = format!("{ACTOR}{session}");
    let there = "SELECT 1 FROM actors WHERE actor=? AND actor NOT IN (SELECT actor FROM deleted)";
    let there: Option<i64> = tx.query_row(there, [&actor], |row| row.get(0)).optional()?;
    let unfinished = there.map(|_| tx.end_stale_actor(&actor)).transpose()?;
    let unfinished = unfinished.unwrap_or_default();
    let mut items = Vec::new();
    for id in session_rows::item_ids(tx, session)? {
        // The Object of a large text can be younger than what was restored.
        items.push(match session_rows::item(tx, tx.cas(), session, &id) {
            Ok(text) => json!({"id": id, "text": text}),
            Err(error) => json!({"id": id, "unreadable": format!("{error:#}")}),
        });
    }
    end_transfers(tx, session, now_ms)?;
    Ok(json!({
        "messages": unfinished.messages,
        "sent": unfinished.sent,
        "effects": unfinished.effects,
        "items": items,
    }))
}

/// The draft shows in the Trash in either direction: the session cannot have it.
fn end_transfers(tx: &Tx<'_>, session: &str, now_ms: i64) -> Result<()> {
    if has_table(tx, "core_library_transfers")? {
        for open in documents::transfers(tx)? {
            if open.session == session {
                let into_trash = open.restore.is_none();
                documents::end(&tx.of::<LibraryTables>(), &open, into_trash, now_ms)?;
            }
        }
    }
    let end = "UPDATE core_session_transfers SET ended=1 WHERE session_id=? AND ended=0";
    tx.execute(end, [session])?;
    Ok(())
}
