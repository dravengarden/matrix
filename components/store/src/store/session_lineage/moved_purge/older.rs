//! The open work of a purged session in a ledger from before the purge. The purge was
//! decided when the session was at rest, so all of it is over, whatever became of it.
use anyhow::Result;
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::{ACTOR, Tx, overwriting};
use crate::{
    actor_ledger::{Connection, LocalCas, unfinished},
    file_origin::has_table,
    session_rows,
    store::library::{documents, rows::LibraryTables},
};

/// The lists of texts in the note of such a purge.
pub(super) const LISTS: [&str; 3] = ["messages", "effects", "items"];

/// Every text of the session that somebody may still look for. `Null` if there is none.
pub(super) fn unread(db: &Connection, cas: &LocalCas, session: &str) -> Result<Value> {
    let open = unfinished(db, &format!("{ACTOR}{session}"))?;
    let mut items = Vec::new();
    for id in session_rows::item_ids(db, session)? {
        // The Object of a large text can be younger than what was restored.
        items.push(match session_rows::item(db, cas, session, &id) {
            Ok(text) => json!({"id": id, "text": text}),
            Err(error) => json!({"id": id, "unreadable": format!("{error:#}")}),
        });
    }
    let unread = json!({"messages": open.messages, "effects": open.effects, "items": items});
    Ok(if texts(&unread) == 0 {
        Value::Null
    } else {
        unread
    })
}

/// How many texts there are.
pub(super) fn texts(unread: &Value) -> usize {
    let lists = LISTS.iter().filter_map(|list| unread[list].as_array());
    lists.map(Vec::len).sum()
}

/// End the actor and the moves of drafts, and send nothing. Returns what was [`unread`].
pub(super) fn close(tx: &Tx<'_>, session: &str, now_ms: i64) -> Result<Value> {
    let unread = unread(tx, tx.cas(), session)?;
    let actor = format!("{ACTOR}{session}");
    let there = "SELECT 1 FROM actors WHERE actor=? AND actor NOT IN (SELECT actor FROM deleted)";
    let there: Option<i64> = tx.query_row(there, [&actor], |row| row.get(0)).optional()?;
    if there.is_some() {
        // The payloads of its effects go here.
        overwriting(tx, || tx.end_stale_actor(&actor))?;
    }
    end_transfers(tx, session, now_ms)?;
    Ok(unread)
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
