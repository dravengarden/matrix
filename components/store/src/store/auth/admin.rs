//! The sign-ins of administrators and the invitations. They are in the settings of
//! the main Store and do not move with the others, but a restore ends them as well. The main Store
//! remembers which restores of both files they have survived, in the commit that
//! ends them, so a crash in between changes nothing.

use anyhow::{Context as _, Result};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior};
use serde_json::Value;

use crate::file_origin::{DataFile, Origins};
use crate::model::settings_keys::{ADMIN_IDENTITIES_SETTING, REGISTRATION_SETTING};
use crate::store::ledger_place::MARKS;

/// Beside the mark of the sign-ins.
const NAME: &str = "auth.admin";
/// Of a file that this start did not observe.
const UNKNOWN: &str = "unknown";

fn last_restore(origins: &Origins, file: DataFile) -> Option<String> {
    let last = origins.last_restore(file)?;
    Some(last.map_or_else(|| "never".to_owned(), |epoch| epoch.to_string()))
}

/// Only a move writes this for sign-ins that go on.
pub(super) fn remember_at_move(tx: &Transaction<'_>, origins: &Origins) -> Result<()> {
    let main = last_restore(origins, DataFile::Main).unwrap_or_else(|| UNKNOWN.to_owned());
    remember(tx, &main, "never")
}

fn remember(tx: &Transaction<'_>, main: &str, auth: &str) -> Result<()> {
    forget_with_the_mark(tx)?;
    tx.execute(
        "INSERT INTO agent_api_operations
         (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
         VALUES(?1,'',?2,?3,0)",
        [MARKS, NAME, &format!("{main} {auth}")],
    )?;
    Ok(())
}

pub(super) fn forget_with_the_mark(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "DELETE FROM agent_api_operations
         WHERE owner_user_id=?1 AND parent_session_id='' AND operation_id=?2",
        [MARKS, NAME],
    )?;
    Ok(())
}

/// At each start after the move: end them if either file was restored since they
/// began, or if that cannot be told. Without the file with the other sign-ins, its
/// restore is found out at a later start.
///
/// # Errors
/// When the main Store cannot be read or written. Then the start must not go on,
/// because a request would find them.
pub(super) fn end_after_a_restore(main: &mut Connection, origins: &Origins) -> Result<()> {
    let tx = main.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let known: Option<String> = tx
        .query_row(
            "SELECT request_hash FROM agent_api_operations
             WHERE owner_user_id=?1 AND parent_session_id='' AND operation_id=?2",
            [MARKS, NAME],
            |row| row.get(0),
        )
        .optional()?;
    let (known_main, known_auth) = known
        .as_deref()
        .and_then(|known| known.split_once(' '))
        .unwrap_or((UNKNOWN, UNKNOWN));
    let now_main = last_restore(origins, DataFile::Main).unwrap_or_else(|| UNKNOWN.to_owned());
    let now_auth = last_restore(origins, DataFile::Auth).unwrap_or_else(|| known_auth.to_owned());
    if now_main == known_main && now_auth == known_auth && now_main != UNKNOWN {
        return Ok(());
    }
    let (sessions, invitations) = end(&tx)?;
    remember(&tx, &now_main, &now_auth)?;
    tx.commit()?;
    tracing::warn!(
        sessions,
        invitations,
        "A file was restored: administrators sign in again, and invitations are void"
    );
    Ok(())
}

/// The sessions of administrators, the token of the first setup and the
/// invitations go: one that was used up would work again. The accounts and the rule
/// who may register stay.
fn end(tx: &Transaction<'_>) -> Result<(usize, usize)> {
    let sessions = empty(
        tx,
        ADMIN_IDENTITIES_SETTING,
        "sessions",
        &["setup_token_hash"],
    )?;
    let invitations = empty(tx, REGISTRATION_SETTING, "tokens", &[])?;
    Ok((sessions, invitations))
}

/// Empty the list in a setting and remove other fields. Returns how many it had.
fn empty(tx: &Transaction<'_>, key: &str, list: &str, others: &[&str]) -> Result<usize> {
    let stored: Option<String> = tx
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
            row.get(0)
        })
        .optional()?;
    let Some(stored) = stored else {
        return Ok(0);
    };
    let mut value: Value =
        serde_json::from_str(&stored).with_context(|| format!("reading {key}"))?;
    // Anything else is read as none at all by `from_setting` as well.
    let Some(fields) = value.as_object_mut() else {
        return Ok(0);
    };
    let had = fields.insert(list.into(), Value::Array(Vec::new()));
    for other in others {
        fields.remove(*other);
    }
    let now = chrono::Utc::now().timestamp_millis();
    tx.execute(
        "UPDATE settings SET value=?2, revision=revision+1, updated_at_ms=?3 WHERE key=?1",
        (key, value.to_string(), now),
    )?;
    Ok(had
        .and_then(|had| had.as_array().map(Vec::len))
        .unwrap_or(0))
}
