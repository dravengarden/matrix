//! Moving only a folder into the Trash: what it holds moves up. The receipt
//! allows to undo that once.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::{
    documents,
    folders::{self, Refused, Written},
    rows::LibraryTables,
};
use crate::{
    actor_ledger::{Connection, CoreTx},
    session_folders::{FolderActor, MovedSessionDelta, SessionFolders},
    store::draft_documents::{
        DraftDocument, FolderTrashOnlyReceiptPayload, MovedDraftReceipt, MovedSessionReceipt,
    },
};

/// The Hub knows the sessions: their owner, project and state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub receipt: String,
    pub user: Option<String>,
    pub sees_all: bool,
    pub folder: String,
    pub at_ms: i64,
    /// Sessions that show in the folder only because of its project.
    pub by_project: Vec<String>,
    /// Sessions that this user may not move.
    pub forbidden: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Undo {
    pub receipt: String,
    pub user: Option<String>,
    pub sees_all: bool,
    /// Whose drafts this user may move without seeing all.
    pub caller: String,
    pub folder: String,
    /// The sessions of the receipt that exist, are not in the Trash, and that
    /// this user may move. The others stay where they are.
    pub sessions: Vec<String>,
}

/// Drafts with their owner, without their texts.
pub type Moved = Vec<(String, DraftDocument)>;

pub type Receipt = (FolderTrashOnlyReceiptPayload, Option<i64>);

/// The receipt, and when it was undone.
///
/// # Errors
/// When the ledger cannot be read.
pub fn receipt(db: &Connection, id: &str) -> Result<Option<Receipt>> {
    let row: Option<(String, Option<i64>)> = db
        .prepare_cached("SELECT payload,undone_at_ms FROM core_library_receipts WHERE id=?")?
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    row.map(|(payload, undone)| {
        let payload = serde_json::from_str(&payload).context("unreadable folder receipt")?;
        Ok((payload, undone))
    })
    .transpose()
}

pub struct Done {
    pub receipt: FolderTrashOnlyReceiptPayload,
    pub moved: Moved,
    written: Written,
}

/// # Errors
/// [`Refused`] with the reason for the user.
pub fn trash(
    mut tree: SessionFolders,
    live: Moved,
    stored: Option<&Receipt>,
    request: &Request,
) -> Result<Done> {
    ensure!(stored.is_none(), "this receipt ID was used already");
    let actor = FolderActor {
        user_id: request.user.clone(),
        sees_all: request.sees_all,
    };
    let before = folders::by_owner(&tree);
    let delta = tree
        .trash_folder_only(
            &actor,
            &request.folder,
            request.at_ms,
            &request.by_project,
            |session| {
                if request.forbidden.iter().any(|id| id == session) {
                    return Err("Not allowed to move another user's session in this folder".into());
                }
                Ok(())
            },
        )
        .map_err(Refused)?;
    let moved: Moved = live
        .into_iter()
        .filter(|(owner, draft)| {
            draft.parent_id.as_ref() == Some(&request.folder)
                && delta.owner.as_ref().is_none_or(|scope| scope == owner)
        })
        .map(|(owner, mut draft)| {
            draft.parent_id.clone_from(&delta.destination);
            (owner, moved_now(draft, request.at_ms))
        })
        .collect();
    let receipt = FolderTrashOnlyReceiptPayload {
        receipt_id: request.receipt.clone(),
        folder_id: request.folder.clone(),
        owner: delta.owner,
        trashed_at_ms: delta.trashed_at_ms,
        destination: delta.destination,
        previous_project: delta.previous_project,
        moved_folders: delta.moved_folders,
        moved_sessions: delta
            .moved_sessions
            .into_iter()
            .map(|moved| MovedSessionReceipt {
                session_id: moved.session_id,
                was_implicit: moved.was_implicit,
            })
            .collect(),
        moved_drafts: moved
            .iter()
            .map(|(owner, draft)| MovedDraftReceipt {
                owner: owner.clone(),
                id: draft.id.clone(),
                revision: draft.revision,
                metadata_revision: draft.metadata_revision,
            })
            .collect(),
    };
    let written = Written::changed(&before, &tree, &delta.affected_owners, delta.pins);
    Ok(Done {
        receipt,
        moved,
        written,
    })
}

fn moved_now(mut draft: DraftDocument, now_ms: i64) -> DraftDocument {
    draft.revision += 1;
    draft.metadata_revision += 1;
    draft.updated_at_ms = now_ms;
    draft
}

/// # Errors
/// [`Refused`] with the reason for the user.
pub fn undo(
    mut tree: SessionFolders,
    live: Moved,
    stored: Option<Receipt>,
    request: &Undo,
    now_ms: i64,
) -> Result<Done> {
    let Some((receipt, undone)) = stored else {
        bail!(Refused(
            "This folder Trash undo receipt is no longer available".into()
        ));
    };
    if receipt.folder_id != request.folder {
        bail!(Refused("Undo receipt does not match this folder".into()));
    }
    if undone.is_some() {
        bail!(Refused(
            "This folder Trash action was already undone".into()
        ));
    }
    let mut drafts = receipt.moved_drafts.iter();
    if !request.sees_all && drafts.any(|draft| draft.owner != request.caller) {
        bail!(Refused(
            "Not allowed to restore another user's drafts".into()
        ));
    }
    let actor = FolderActor {
        user_id: request.user.clone(),
        sees_all: request.sees_all,
    };
    let sessions: Vec<_> = receipt
        .moved_sessions
        .iter()
        .map(|moved| MovedSessionDelta {
            session_id: moved.session_id.clone(),
            was_implicit: moved.was_implicit,
        })
        .collect();
    let before = folders::by_owner(&tree);
    let (owners, places) = tree
        .undo_trash_folder_only(
            &actor,
            &receipt.folder_id,
            receipt.trashed_at_ms,
            receipt.destination.as_deref(),
            receipt.previous_project.as_deref(),
            &receipt.moved_folders,
            &sessions,
            |session| {
                let known = request.sessions.iter().any(|id| id == session);
                known.then_some(()).ok_or_else(String::new)
            },
        )
        .map_err(Refused)?;
    // A draft that was moved again meanwhile stays where it is.
    let moved = live
        .into_iter()
        .filter(|(owner, draft)| {
            draft.parent_id == receipt.destination
                && receipt.moved_drafts.iter().any(|moved| {
                    (&moved.owner, &moved.id, moved.metadata_revision)
                        == (owner, &draft.id, draft.metadata_revision)
                })
        })
        .map(|(owner, mut draft)| {
            draft.parent_id = Some(receipt.folder_id.clone());
            (owner, moved_now(draft, now_ms))
        })
        .collect();
    Ok(Done {
        written: Written::changed(&before, &tree, &owners, places),
        receipt,
        moved,
    })
}

/// # Errors
/// When a row cannot be written.
pub fn write(tx: &CoreTx<'_, LibraryTables>, done: &Done, undone: bool, now_ms: i64) -> Result<()> {
    folders::write(tx, &done.written, now_ms)?;
    for (owner, head) in &done.moved {
        documents::move_draft(tx, owner, head)?;
    }
    let receipt = &done.receipt;
    if undone {
        let marked = tx.execute(
            "UPDATE core_library_receipts SET undone_at_ms=? WHERE id=? AND undone_at_ms IS NULL",
            params![now_ms, receipt.receipt_id],
        )?;
        ensure!(marked == 1, "the folder receipt was undone already");
        return Ok(());
    }
    put(tx, receipt, None)
}

pub(super) fn put(
    tx: &CoreTx<'_, LibraryTables>,
    receipt: &FolderTrashOnlyReceiptPayload,
    undone_at_ms: Option<i64>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_library_receipts VALUES(?,?,?)",
        params![
            receipt.receipt_id,
            serde_json::to_string(receipt)?,
            undone_at_ms
        ],
    )?;
    Ok(())
}
