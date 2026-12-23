//! Drafts on their way between a session and the Trash. The library records the
//! move, and until it ends the draft is in neither place.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize};

use super::{Changed, Draft, Facts, LibraryTables, Stored, decide, json, purge, stored, tombstone};
use crate::{
    actor_ledger::{Connection, CoreTx},
    store::{
        Store,
        draft_documents::{DraftDocument, DraftResult},
        library::folders::Refused,
    },
};

/// How a restore into a session is recognized when it is asked for again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restore {
    pub owner: String,
    pub operation: String,
    pub session: String,
    pub document: String,
    pub expected_revision: i64,
    pub expected_trashed_at_ms: i64,
    /// The new row of the session.
    pub row: String,
    /// Its `cmid`, which outlives a restart.
    pub row_key: String,
}

/// A draft on its way between a session and the Trash. The main Store decides
/// in the transaction that changes the drafts of the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// New for each attempt. A client may repeat its operation after the
    /// session has refused it, so the operation does not name one attempt.
    pub id: String,
    pub owner: String,
    pub operation: String,
    pub session: String,
    pub document: String,
    /// The `cmid` of the row in the session, or its ID if it has none.
    pub row_key: String,
    /// None on the way into the Trash.
    pub restore: Option<Restore>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Began {
    /// Change the session now, then end the transfer.
    Recorded {
        /// The attempt that is open, also when it is asked for again.
        transfer: String,
        document: Box<DraftDocument>,
    },
    /// It was archived before. The row has to leave the session all the same.
    Archived(Box<DraftDocument>),
    Restored {
        row: Option<String>,
    },
    Purged {
        id: String,
        revision: i64,
    },
    NotFound,
    Conflict(String),
    Invalid(String),
}

const TRANSFER: &str = "SELECT id,owner,operation,session,document,row_key,restore
     FROM core_library_transfers";

fn transfer_row(row: &Row<'_>) -> rusqlite::Result<Transfer> {
    let restore: Option<String> = row.get(6)?;
    Ok(Transfer {
        id: row.get(0)?,
        owner: row.get(1)?,
        operation: row.get(2)?,
        session: row.get(3)?,
        document: row.get(4)?,
        row_key: row.get(5)?,
        restore: match restore {
            Some(_) => Some(json(row, 6)?),
            None => None,
        },
    })
}

pub(super) fn transfer_of(
    db: &Connection,
    owner: &str,
    document: &str,
) -> Result<Option<Transfer>> {
    Ok(db
        .prepare_cached(&format!("{TRANSFER} WHERE owner=? AND document=?"))?
        .query_row([owner, document], transfer_row)
        .optional()?)
}

/// Every transfer that has not ended.
///
/// # Errors
/// When the ledger cannot be read.
pub fn transfers(db: &Connection) -> Result<Vec<Transfer>> {
    Ok(db
        .prepare_cached(&format!("{TRANSFER} ORDER BY owner,operation"))?
        .query_map([], transfer_row)?
        .collect::<Result<_, _>>()?)
}

/// A session takes part in one transfer at a time.
fn refuse_busy(db: &Connection, session: &str) -> Result<()> {
    let busy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_library_transfers WHERE session=?)",
        [session],
        |row| row.get(0),
    )?;
    if busy {
        bail!(Refused(
            "Another draft of this session is being moved; try again".into()
        ));
    }
    Ok(())
}

/// Start to move a session draft into the Trash. It shows there when the
/// transfer ends.
///
/// # Errors
/// [`Refused`] while the session has another transfer.
pub fn begin_archive(
    db: &Connection,
    facts: Facts,
    draft: &Draft,
    id: &str,
    session: &str,
    row_key: &str,
    now_ms: i64,
) -> Result<(Began, Option<(Changed, Transfer)>)> {
    let mut transfer = Transfer {
        id: id.to_owned(),
        owner: draft.owner.clone(),
        operation: draft.mutation.operation_id.clone(),
        session: session.to_owned(),
        document: draft.mutation.document_id.clone(),
        row_key: row_key.to_owned(),
        restore: None,
    };
    ensure!(draft.origin.is_some(), "a session draft has an origin");
    let same_hash = facts
        .receipt
        .as_ref()
        .is_some_and(|receipt| receipt.request_hash == draft.request_hash);
    if same_hash && let Some(open) = &facts.transfer {
        transfer.id.clone_from(&open.id);
        if *open == transfer {
            let hidden = facts.target.context("a transfer lost its draft")?;
            let document = Box::new(hidden.document);
            let transfer = transfer.id;
            return Ok((Began::Recorded { transfer, document }, None));
        }
        id.clone_into(&mut transfer.id);
    }
    let known = facts.receipt.is_some();
    let (result, changed) = decide(facts, draft, now_ms)?;
    Ok(match (result, changed) {
        (DraftResult::Applied(document), Some(changed)) => {
            refuse_busy(db, session)?;
            let began = Began::Recorded {
                transfer: transfer.id.clone(),
                document: Box::new(document),
            };
            (began, Some((changed, transfer)))
        }
        (DraftResult::Applied(document), None) => {
            ensure!(known, "a draft without a change has a receipt");
            (Began::Archived(Box::new(document)), None)
        }
        (DraftResult::Purged { id, revision }, _) => (Began::Purged { id, revision }, None),
        (DraftResult::Invalid(reason), _) => (Began::Invalid(reason), None),
        (DraftResult::Conflict(_), _) => (
            Began::Conflict("Archive operation conflicted; refresh and try again".into()),
            None,
        ),
    })
}

/// Start to move a draft from the Trash back into its session. It is hidden
/// from here on.
///
/// # Errors
/// [`Refused`] while the session has another transfer.
pub fn begin_restore(
    db: &Connection,
    id: &str,
    restore: &Restore,
) -> Result<(Began, Option<Transfer>)> {
    const CHANGED: &str = "Draft changed or was already restored elsewhere; refresh and try again";
    let (owner, target) = (restore.owner.as_str(), restore.document.as_str());
    if let Some(gone) = tombstone(db, owner, target)? {
        let same = gone.restore_op_id.as_ref() == Some(&restore.operation)
            && gone.restore_session_id.as_ref() == Some(&restore.session)
            && gone.restore_expected_revision == Some(restore.expected_revision)
            && gone.restore_expected_trashed_at_ms == Some(restore.expected_trashed_at_ms);
        let (id, revision) = (target.to_owned(), gone.revision);
        let began = if same {
            let row = gone.restored_row_id;
            Began::Restored { row }
        } else {
            Began::Purged { id, revision }
        };
        return Ok((began, None));
    }
    let Some(Stored { document, .. }) = stored(db, owner, target)? else {
        return Ok((Began::NotFound, None));
    };
    if let Some(open) = transfer_of(db, owner, target)? {
        let began = if open.restore.as_ref() == Some(restore) {
            Began::Recorded {
                transfer: open.id,
                document: Box::new(document),
            }
        } else {
            Began::Conflict(CHANGED.into())
        };
        return Ok((began, None));
    }
    if !document.deleted
        || document.revision != restore.expected_revision
        || document.trashed_at_ms != Some(restore.expected_trashed_at_ms)
        || document.source_session_id.as_ref() != Some(&restore.session)
    {
        return Ok((Began::Conflict(CHANGED.into()), None));
    }
    refuse_busy(db, &restore.session)?;
    let transfer = Transfer {
        id: id.to_owned(),
        owner: restore.owner.clone(),
        operation: restore.operation.clone(),
        session: restore.session.clone(),
        document: restore.document.clone(),
        row_key: restore.row_key.clone(),
        restore: Some(restore.clone()),
    };
    let began = Began::Recorded {
        transfer: transfer.id.clone(),
        document: Box::new(document),
    };
    Ok((began, Some(transfer)))
}

/// # Errors
/// When the row cannot be written.
pub fn begin(tx: &CoreTx<'_, LibraryTables>, transfer: &Transfer, now_ms: i64) -> Result<()> {
    let restore = transfer
        .restore
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    tx.execute(
        "INSERT INTO core_library_transfers VALUES(?,?,?,?,?,?,?,?)",
        params![
            transfer.id,
            transfer.owner,
            transfer.operation,
            transfer.session,
            transfer.document,
            transfer.row_key,
            restore,
            now_ms
        ],
    )?;
    Ok(())
}

impl Store {
    /// What the main Store has decided about a transfer that an earlier process
    /// left open: whether the draft has left the session, or is back in it.
    ///
    /// Until a transfer ends, the Hub keeps the row in the session from being
    /// changed or sent. So nobody else can have removed it.
    ///
    /// # Errors
    /// When the Store cannot be read. The draft then stays hidden.
    pub async fn draft_transfer_decided(&self, transfer: &Transfer) -> Result<bool> {
        let there = self
            .session_has_draft(&transfer.session, &transfer.row_key)
            .await?;
        Ok(there == transfer.restore.is_some())
    }
}

/// End a transfer as the session has decided.
///
/// # Errors
/// When a row cannot be written.
pub fn end(
    tx: &CoreTx<'_, LibraryTables>,
    transfer: &Transfer,
    commit: bool,
    now_ms: i64,
) -> Result<()> {
    let key = [&transfer.owner, &transfer.document];
    match (&transfer.restore, commit) {
        // It shows once the transfer is gone.
        (None, true) | (Some(_), false) => {}
        (None, false) => {
            tx.execute(
                "DELETE FROM core_library_documents WHERE owner=? AND id=?",
                key,
            )?;
            tx.execute(
                "DELETE FROM core_library_document_receipts WHERE owner=? AND operation=?",
                [&transfer.owner, &transfer.operation],
            )?;
        }
        (Some(restore), true) => {
            purge(
                tx,
                &transfer.owner,
                &transfer.document,
                now_ms,
                Some(restore),
            )?;
        }
    }
    let ended = tx.execute(
        "DELETE FROM core_library_transfers WHERE id=?",
        [&transfer.id],
    )?;
    ensure!(ended == 1, "the draft transfer is not open");
    Ok(())
}

/// The transfer of this operation, if it is open.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open_transfer(db: &Connection, owner: &str, operation: &str) -> Result<Option<Transfer>> {
    Ok(db
        .prepare_cached(&format!("{TRANSFER} WHERE owner=? AND operation=?"))?
        .query_row([owner, operation], transfer_row)
        .optional()?)
}

/// Whether an operation that is no longer open moved its draft.
///
/// # Errors
/// When the ledger cannot be read.
pub fn transferred(db: &Connection, owner: &str, operation: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_library_document_receipts
                       WHERE owner=?1 AND operation=?2)
             OR EXISTS(SELECT 1 FROM core_library_document_tombstones
                       WHERE owner=?1 AND restore_operation=?2)",
        [owner, operation],
        |row| row.get(0),
    )?)
}
