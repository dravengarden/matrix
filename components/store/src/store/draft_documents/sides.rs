//! Every read and change of drafts outside a move of the library. It asks
//! first which side has them: the main Store, or the Home ledger.
use anyhow::{Result, bail, ensure};

use super::{
    AtomicFolderTrashOutcome, DraftArchiveOptions, DraftDocument, DraftMutation,
    DraftMutationOutcome, DraftTombstone, DraftTrashRestoreRecord, FolderTrashOnlyReceiptPayload,
    MovedSessionReceipt, PurgeDraftError, PurgeDraftTarget, Store,
};
use crate::{
    session_folders::{FolderActor, FolderOwner, SessionFolder},
    store::library::{
        documents::{self, Draft, Origin},
        folder_only,
        folders::Refused,
        rows::{Command, Reply},
        side::HomeLibrary,
    },
};

fn unexpected<T>() -> Result<T> {
    bail!("the library answered something else")
}

/// Trash of only a folder, as the Hub has worked it out.
pub struct FolderTrash<'a> {
    pub receipt_id: &'a str,
    pub folder_id: &'a str,
    pub owner_scope: Option<&'a str>,
    pub trashed_at_ms: i64,
    pub destination: Option<&'a str>,
    pub previous_project: Option<&'a str>,
    pub moved_folders: &'a [String],
    pub moved_sessions: &'a [MovedSessionReceipt],
    pub folders_by_owner: &'a [(FolderOwner, Vec<SessionFolder>)],
    pub pins: &'a [(String, Option<String>)],
}

impl HomeLibrary {
    async fn mutate_draft(
        &self,
        owner: &str,
        mutation: &DraftMutation,
        shared: &[SessionFolder],
        opts: &DraftArchiveOptions<'_>,
    ) -> Result<DraftMutationOutcome> {
        let reply = self
            .with_draft(Draft::new(owner, mutation, shared, opts)?, Command::Draft)
            .await?;
        let Reply::Draft { result, folder } = reply else {
            return unexpected();
        };
        Ok(DraftMutationOutcome {
            result: *result,
            imported_folder: folder.map(|folder| *folder),
        })
    }
}

impl Draft {
    /// A change as the routes and tools ask for it.
    ///
    /// # Errors
    /// When it cannot be written as JSON.
    pub fn new(
        owner: &str,
        mutation: &DraftMutation,
        shared: &[SessionFolder],
        opts: &DraftArchiveOptions<'_>,
    ) -> Result<Self> {
        Ok(Self {
            owner: owner.to_owned(),
            mutation: mutation.clone(),
            request_hash: match opts.request_hash_override {
                Some(hash) => hash.to_owned(),
                None => crate::digest::hex_sha256(&serde_json::to_vec(mutation)?),
            },
            origin: opts.allow_session_provenance.then(|| Origin {
                raw_content_json: opts.raw_content_json.map(str::to_owned),
                source_origin_json: opts.source_origin_json.map(str::to_owned),
                is_recovery: opts.source_is_recovery,
            }),
            folders: shared.to_vec(),
        })
    }
}

/// Ask the side that has the drafts.
macro_rules! read {
    ($store:expr, $main:expr, |$db:ident $(, $name:ident)*| $home:expr) => {
        match $store.library_home().await? {
            None => $main.await,
            Some(home) => {
                $(let $name = $name.to_owned();)*
                home.read(move |$db| $home).await
            }
        }
    };
}

impl Store {
    /// Bounded metadata-only keyset page, in the order of the IDs.
    ///
    /// # Errors
    /// When the side that has the drafts cannot be read. So for every read here.
    pub async fn draft_documents_page(
        &self,
        owner: &str,
        after: Option<&str>,
        limit: i64,
        include_deleted: bool,
    ) -> Result<Vec<DraftDocument>> {
        ensure!((1..=200).contains(&limit), "invalid document page limit");
        let main = self.main_draft_documents_page(owner, after, limit, include_deleted);
        let after = after.unwrap_or("");
        read!(self, main, |db, owner, after| documents::page(
            db,
            &owner,
            Some(&after),
            limit,
            include_deleted
        ))
    }

    pub async fn draft_documents(&self, owner: &str) -> Result<Vec<DraftDocument>> {
        let main = self.main_draft_documents(owner);
        read!(self, main, |db, owner| documents::list(db, &owner))
    }

    pub async fn draft_document(&self, owner: &str, id: &str) -> Result<Option<DraftDocument>> {
        let main = self.main_draft_document(owner, id);
        read!(self, main, |db, owner, id| documents::document(
            db, &owner, &id
        ))
    }

    /// One kept snapshot with its content.
    pub async fn draft_history_snapshot(
        &self,
        owner: &str,
        id: &str,
        revision: i64,
    ) -> Result<Option<DraftDocument>> {
        let main = self.main_draft_history_snapshot(owner, id, revision);
        read!(self, main, |db, owner, id| documents::version(
            db, &owner, &id, revision
        ))
    }

    pub async fn draft_history(&self, owner: &str, id: &str) -> Result<Vec<DraftDocument>> {
        let main = self.main_draft_history(owner, id);
        read!(self, main, |db, owner, id| documents::history(
            db, &owner, &id
        ))
    }

    /// Receipts survive a lost response and do not depend on the code sandbox.
    /// The row commits in the same transaction as its document mutation.
    pub async fn draft_operation_document(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Option<String>> {
        let main = self.main_draft_operation_document(owner, operation);
        read!(self, main, |db, owner, operation| {
            documents::operation_document(db, &owner, &operation)
        })
    }

    /// Look up a permanent-deletion tombstone for `(owner, id)`.
    pub async fn draft_tombstone(&self, owner: &str, id: &str) -> Result<Option<DraftTombstone>> {
        let main = self.main_draft_tombstone(owner, id);
        read!(self, main, |db, owner, id| documents::tombstone(
            db, &owner, &id
        ))
    }

    pub async fn draft_trash_for_restore(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<Option<DraftTrashRestoreRecord>> {
        let main = self.main_draft_trash_for_restore(owner, id);
        read!(self, main, |db, owner, id| documents::for_restore(
            db, &owner, &id
        ))
    }

    /// Every draft in the Trash: owner, ID, and since when.
    pub async fn list_trashed_drafts_for_retention(&self) -> Result<Vec<(String, String, i64)>> {
        let main = self.main_list_trashed_drafts_for_retention();
        read!(self, main, |db| documents::trashed(db))
    }

    /// A receipt of a folder that went into the Trash alone, and when it was
    /// undone.
    pub async fn load_folder_trash_only_receipt(
        &self,
        receipt_id: &str,
    ) -> Result<Option<(FolderTrashOnlyReceiptPayload, Option<i64>)>> {
        let main = self.main_folder_trash_only_receipt(receipt_id);
        read!(self, main, |db, receipt_id| folder_only::receipt(
            db,
            &receipt_id
        ))
    }

    /// Change a draft. `shared` are the folders that this owner sees.
    ///
    /// # Errors
    /// [`Refused`] with a reason for the user, and when the side that has the
    /// drafts takes no change now. So for every change here.
    pub async fn mutate_draft_document_with_options(
        &self,
        owner: &str,
        mutation: &DraftMutation,
        shared: &[SessionFolder],
        opts: &DraftArchiveOptions<'_>,
    ) -> Result<DraftMutationOutcome> {
        match self.library_writer().await? {
            None => {
                let change = self.main_mutate_draft_document(owner, mutation, shared, opts);
                Box::pin(change).await
            }
            Some(home) => home.mutate_draft(owner, mutation, shared, opts).await,
        }
    }

    /// Delete drafts of the Trash for ever, all or none.
    pub async fn purge_trashed_drafts(
        &self,
        owner: &str,
        targets: &[PurgeDraftTarget],
    ) -> Result<Result<Vec<(String, i64)>, PurgeDraftError>> {
        let Some(home) = self.library_writer().await? else {
            return self
                .purge_trashed_drafts_with_restore_receipt(owner, targets, None)
                .await;
        };
        let purge = Command::PurgeDrafts {
            owner: owner.to_owned(),
            targets: targets.to_vec(),
        };
        match home.command(purge).await {
            Ok(Reply::PurgedDrafts(purged)) => Ok(Ok(purged)),
            Ok(_) => unexpected(),
            Err(error) => match error.downcast::<PurgeDraftError>() {
                Ok(refused) => Ok(Err(refused)),
                Err(error) => {
                    let Refused(reason) = error.downcast()?;
                    Ok(Err(PurgeDraftError::Conflict(reason)))
                }
            },
        }
    }

    /// Delete a draft for ever if it is in the Trash since exactly then.
    /// Returns its last revision.
    pub async fn purge_expired_draft(
        &self,
        owner: &str,
        id: &str,
        expected_trashed_at_ms: i64,
    ) -> Result<Option<i64>> {
        let Some(home) = self.library_writer().await? else {
            return self
                .main_purge_expired_draft(owner, id, expected_trashed_at_ms)
                .await;
        };
        let purge = Command::PurgeExpiredDraft {
            owner: owner.to_owned(),
            document: id.to_owned(),
            trashed_at_ms: expected_trashed_at_ms,
        };
        let Reply::PurgedDrafts(purged) = home.command(purge).await? else {
            return unexpected();
        };
        Ok(purged.first().map(|(_, revision)| *revision))
    }

    /// Store a folder that went into the Trash alone, with everything that moved
    /// up, and a receipt. The ledger applies the rules once more itself.
    pub async fn atomic_folder_trash_only(
        &self,
        actor: &FolderActor,
        trash: FolderTrash<'_>,
    ) -> Result<AtomicFolderTrashOutcome> {
        let Some(home) = self.library_writer().await? else {
            return Box::pin(self.main_folder_trash_only(trash)).await;
        };
        let by_project = trash
            .moved_sessions
            .iter()
            .filter(|moved| moved.was_implicit);
        let request = folder_only::Request {
            receipt: trash.receipt_id.to_owned(),
            user: actor.user_id.clone(),
            sees_all: actor.sees_all,
            folder: trash.folder_id.to_owned(),
            at_ms: trash.trashed_at_ms,
            by_project: by_project.map(|moved| moved.session_id.clone()).collect(),
            // The Hub has refused the change if there was one.
            forbidden: Vec::new(),
        };
        let reply = home.command(Command::TrashFolderOnly(request)).await?;
        let Reply::FolderOnly { receipt, drafts } = reply else {
            return unexpected();
        };
        Ok(AtomicFolderTrashOutcome {
            receipt: *receipt,
            moved_draft_docs: drafts,
        })
    }

    /// Undo it once. The inner error is for the user.
    pub async fn atomic_undo_folder_trash_only(
        &self,
        actor: &FolderActor,
        caller: &str,
        receipt: &FolderTrashOnlyReceiptPayload,
        folders_by_owner: &[(FolderOwner, Vec<SessionFolder>)],
        pins: &[(String, Option<String>)],
    ) -> Result<Result<Vec<(String, DraftDocument)>, String>> {
        let Some(home) = self.library_writer().await? else {
            let undo = self.main_undo_folder_trash_only(receipt, folders_by_owner, pins);
            return Box::pin(undo).await;
        };
        let undo = folder_only::Undo {
            receipt: receipt.receipt_id.clone(),
            user: actor.user_id.clone(),
            sees_all: actor.sees_all,
            caller: caller.to_owned(),
            folder: receipt.folder_id.clone(),
            sessions: pins.iter().map(|(session, _)| session.clone()).collect(),
        };
        match home.command(Command::UndoFolderOnly(undo)).await {
            Ok(Reply::FolderOnly { drafts, .. }) => Ok(Ok(drafts)),
            Ok(_) => unexpected(),
            Err(error) => {
                let Refused(reason) = error.downcast()?;
                Ok(Err(reason))
            }
        }
    }
}
