//! Drafts in the Home ledger. The rules are those of
//! [`draft_documents`](crate::store::draft_documents), which decides them
//! while the main Store has them.
//!
//! The log keeps the command of each turn. So a command only names what it
//! changes; the texts come beside it, or a draft that is deleted for ever
//! would stay readable there.
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Weak},
};

use anyhow::{Context as _, Result, bail, ensure};
use parking_lot::Mutex;
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize};

use super::{folders, rows::LibraryTables};
use crate::{
    actor_ledger::{Connection, CoreTx},
    session_folders::{SessionFolder, SessionFolders},
    store::{
        draft_documents::{
            DraftChange, DraftDocument, DraftKind, DraftMutation, DraftResult, DraftTombstone,
            DraftTrashRestoreRecord, HISTORY_LIMIT, apply, has_unrepresented_acp_blocks,
            keeps_snapshot, legacy_stored, resolve_live_restore_parent,
        },
        workspace_documents::Removed,
    },
};

mod copy;
pub mod draft_folders;
mod transfers;

pub use copy::Drafts;
use transfers::transfer_of;
pub use transfers::{
    Began, Restore, Transfer, begin, begin_archive, begin_restore, end, open_transfer, transferred,
    transfers,
};

/// One change of a draft, with everything the log must not keep.
#[derive(Clone, Debug, Serialize)]
pub struct Draft {
    pub owner: String,
    pub mutation: DraftMutation,
    /// Recognizes the same request again.
    pub request_hash: String,
    /// Only for a draft that comes from a session.
    pub origin: Option<Origin>,
    /// The folders that the Hub shows this owner. It writes them later, so the
    /// ledger may not know a new one yet.
    pub folders: Vec<SessionFolder>,
}

/// What a session draft has that a document cannot show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Origin {
    pub raw_content_json: Option<String>,
    pub source_origin_json: Option<String>,
    pub is_recovery: bool,
}

/// How a command names a [`Draft`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Named {
    pub owner: String,
    pub document: String,
    pub operation: String,
    pub sha256: String,
}

/// The drafts of commands that run now. They live as long as their caller
/// waits; a command that outlives it is refused.
#[derive(Clone, Default)]
pub struct Beside(Arc<Mutex<HashMap<String, Weak<Draft>>>>);

impl Beside {
    /// Hold the draft until the command has ended.
    ///
    /// # Errors
    /// When it cannot be written as JSON.
    pub fn put(&self, draft: Draft) -> Result<(Named, Arc<Draft>)> {
        let named = Named {
            owner: draft.owner.clone(),
            document: draft.mutation.document_id.clone(),
            operation: draft.mutation.operation_id.clone(),
            sha256: crate::digest::hex_sha256(&serde_json::to_vec(&draft)?),
        };
        let mut drafts = self.0.lock();
        drafts.retain(|_, draft| draft.strong_count() > 0);
        let draft = match drafts.get(&named.sha256).and_then(Weak::upgrade) {
            Some(same) => same,
            None => Arc::new(draft),
        };
        drafts.insert(named.sha256.clone(), Arc::downgrade(&draft));
        Ok((named, draft))
    }

    /// # Errors
    /// When the caller has gone.
    pub fn get(&self, named: &Named) -> Result<Arc<Draft>> {
        let found = self.0.lock().get(&named.sha256).and_then(Weak::upgrade);
        found.context("the text of this draft change is gone")
    }
}

/// A draft with its Trash data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Stored {
    document: DraftDocument,
    origin: Origin,
}

fn json<T: serde::de::DeserializeOwned>(row: &Row<'_>, at: usize) -> rusqlite::Result<T> {
    let text: String = row.get(at)?;
    serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(at, rusqlite::types::Type::Text, error.into())
    })
}

/// The document of a row that starts with `text, trashed_at_ms, source_session`.
fn with_trash(row: &Row<'_>) -> rusqlite::Result<DraftDocument> {
    let mut document: DraftDocument = json(row, 0)?;
    document.trashed_at_ms = row.get(1)?;
    document.source_session_id = row.get(2)?;
    Ok(document)
}

/// A draft that moves between a session and the Trash is in neither.
const VISIBLE: &str = "NOT EXISTS(SELECT 1 FROM core_library_transfers t
     WHERE t.owner=d.owner AND t.document=d.id)";

/// Every draft of the owner without its text, hidden ones too.
fn heads(db: &Connection, owner: &str) -> Result<Vec<DraftDocument>> {
    Ok(db
        .prepare_cached(
            "SELECT head,trashed_at_ms,source_session FROM core_library_documents
             WHERE owner=? ORDER BY id",
        )?
        .query_map([owner], with_trash)?
        .collect::<Result<_, _>>()?)
}

fn stored(db: &Connection, owner: &str, id: &str) -> Result<Option<Stored>> {
    Ok(db
        .prepare_cached(
            "SELECT document,trashed_at_ms,source_session,raw_content,source_origin,
                    source_is_recovery
             FROM core_library_documents WHERE owner=? AND id=?",
        )?
        .query_row([owner, id], |row| {
            Ok(Stored {
                document: with_trash(row)?,
                origin: Origin {
                    raw_content_json: row.get(3)?,
                    source_origin_json: row.get(4)?,
                    is_recovery: row.get(5)?,
                },
            })
        })
        .optional()?)
}

/// # Errors
/// When the ledger cannot be read.
pub fn list(db: &Connection, owner: &str) -> Result<Vec<DraftDocument>> {
    page(db, owner, None, i64::MAX, true)
}

/// Every draft in the Trash with its owner, and since when it is there.
///
/// # Errors
/// When the ledger cannot be read.
pub fn trashed(db: &Connection) -> Result<Vec<(String, String, i64)>> {
    Ok(db
        .prepare_cached(&format!(
            "SELECT owner,id,trashed_at_ms FROM core_library_documents d
             WHERE trashed_at_ms IS NOT NULL AND {VISIBLE} ORDER BY owner,id"
        ))?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?)
}

/// Without the texts, in the order of the IDs.
///
/// # Errors
/// When the ledger cannot be read.
pub fn page(
    db: &Connection,
    owner: &str,
    after: Option<&str>,
    limit: i64,
    include_deleted: bool,
) -> Result<Vec<DraftDocument>> {
    Ok(db
        .prepare_cached(&format!(
            "SELECT head,trashed_at_ms,source_session FROM core_library_documents d
             WHERE owner=? AND id>? AND (? OR trashed_at_ms IS NULL) AND {VISIBLE}
             ORDER BY id LIMIT ?"
        ))?
        .query_map(
            params![owner, after.unwrap_or(""), include_deleted, limit],
            with_trash,
        )?
        .collect::<Result<_, _>>()?)
}

/// # Errors
/// When the ledger cannot be read.
pub fn document(db: &Connection, owner: &str, id: &str) -> Result<Option<DraftDocument>> {
    Ok(for_restore(db, owner, id)?.map(|record| record.document))
}

/// With what a restore into its session needs.
///
/// # Errors
/// When the ledger cannot be read.
pub fn for_restore(
    db: &Connection,
    owner: &str,
    id: &str,
) -> Result<Option<DraftTrashRestoreRecord>> {
    if transfer_of(db, owner, id)?.is_some() {
        return Ok(None);
    }
    Ok(stored(db, owner, id)?.map(Stored::into_record))
}

impl Stored {
    fn into_record(self) -> DraftTrashRestoreRecord {
        DraftTrashRestoreRecord {
            document: self.document,
            raw_content_json: self.origin.raw_content_json,
            source_origin_json: self.origin.source_origin_json,
            source_is_recovery: self.origin.is_recovery,
        }
    }
}

/// The kept versions, newest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn history(db: &Connection, owner: &str, id: &str) -> Result<Vec<DraftDocument>> {
    Ok(db
        .prepare_cached(
            "SELECT value FROM core_library_document_history
             WHERE owner=? AND document=? ORDER BY revision DESC LIMIT ?",
        )?
        .query_map(params![owner, id, HISTORY_LIMIT], |row| json(row, 0))?
        .collect::<Result<_, _>>()?)
}

/// # Errors
/// When the ledger cannot be read.
pub fn version(
    db: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
) -> Result<Option<DraftDocument>> {
    Ok(db
        .prepare_cached(
            "SELECT value FROM core_library_document_history
             WHERE owner=? AND document=? AND revision=?",
        )?
        .query_row(params![owner, id, revision], |row| json(row, 0))
        .optional()?)
}

/// The draft that an operation changed.
///
/// # Errors
/// When the ledger cannot be read.
pub fn operation_document(db: &Connection, owner: &str, operation: &str) -> Result<Option<String>> {
    Ok(receipt(db, owner, operation)?.map(|receipt| receipt.document))
}

/// Set when a draft was deleted for ever, or restored into its session.
///
/// # Errors
/// When the ledger cannot be read.
pub fn tombstone(db: &Connection, owner: &str, id: &str) -> Result<Option<DraftTombstone>> {
    Ok(db
        .prepare_cached(
            "SELECT revision,purged_at_ms,restore_operation,restored_row,restore_session,
                    restore_expected_revision,restore_expected_trashed_at_ms
             FROM core_library_document_tombstones WHERE owner=? AND document=?",
        )?
        .query_row([owner, id], |row| {
            Ok(DraftTombstone {
                revision: row.get(0)?,
                purged_at_ms: row.get(1)?,
                restore_op_id: row.get(2)?,
                restored_row_id: row.get(3)?,
                restore_session_id: row.get(4)?,
                restore_expected_revision: row.get(5)?,
                restore_expected_trashed_at_ms: row.get(6)?,
            })
        })
        .optional()?)
}

struct Receipt {
    request_hash: String,
    document: String,
    purged_revision: Option<i64>,
}

fn receipt(db: &Connection, owner: &str, operation: &str) -> Result<Option<Receipt>> {
    Ok(db
        .prepare_cached(
            "SELECT request_hash,document,purged_revision FROM core_library_document_receipts
             WHERE owner=? AND operation=?",
        )?
        .query_row([owner, operation], |row| {
            Ok(Receipt {
                request_hash: row.get(0)?,
                document: row.get(1)?,
                purged_revision: row.get(2)?,
            })
        })
        .optional()?)
}

/// What the rules need for one change.
pub struct Facts {
    receipt: Option<Receipt>,
    heads: Vec<DraftDocument>,
    /// With its text.
    target: Option<Stored>,
    tombstone: Option<i64>,
    transfer: Option<Transfer>,
    /// Draft folders of early releases, by the folder that replaced them.
    imports: HashMap<String, String>,
    newest_version_ms: Option<i64>,
    folders: SessionFolders,
}

impl Facts {
    /// # Errors
    /// When the ledger cannot be read.
    pub fn read(db: &Connection, draft: &Draft) -> Result<Self> {
        let (owner, mutation) = (draft.owner.as_str(), &draft.mutation);
        let id = mutation.document_id.as_str();
        Ok(Self {
            receipt: receipt(db, owner, &mutation.operation_id)?,
            heads: heads(db, owner)?,
            target: stored(db, owner, id)?,
            tombstone: tombstone(db, owner, id)?.map(|gone| gone.revision),
            transfer: transfer_of(db, owner, id)?,
            imports: db
                .prepare_cached(
                    "SELECT document,folder FROM core_library_folder_imports WHERE owner=?",
                )?
                .query_map([owner], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?,
            newest_version_ms: db
                .prepare_cached(
                    "SELECT value FROM core_library_document_history
                     WHERE owner=? AND document=? ORDER BY revision DESC LIMIT 1",
                )?
                .query_row([owner, id], |row| json::<DraftDocument>(row, 0))
                .optional()?
                .map(|version| version.updated_at_ms),
            folders: folders::read(db)?.tree()?,
        })
    }
}

/// What a change stores.
pub struct Changed {
    next: DraftDocument,
    origin: Origin,
    /// The text before it, if it becomes a version.
    version: Option<DraftDocument>,
    /// A draft folder of an early release that comes out of the Trash becomes
    /// a folder of the sidebar.
    folder: Option<FolderImport>,
}

struct FolderImport {
    id: String,
    /// None if the folder is there already.
    new: Option<SessionFolder>,
}

impl Changed {
    /// The new sidebar folder, if any.
    #[must_use]
    pub fn new_folder(&self) -> Option<&SessionFolder> {
        self.folder.as_ref()?.new.as_ref()
    }
}

/// The answer to a request that changes nothing: one that was sent before, or
/// one that is refused before its own rules.
fn answered(facts: &Facts, draft: &Draft) -> Result<Option<DraftResult>> {
    let mutation = &draft.mutation;
    let invalid = |reason: &str| Ok(Some(DraftResult::Invalid(reason.into())));
    let purged = |id: &str, revision| {
        let id = id.to_owned();
        Ok(Some(DraftResult::Purged { id, revision }))
    };
    let creates_from_session = matches!(
        mutation.change,
        DraftChange::Create {
            source_session_id: Some(_),
            ..
        }
    );
    if creates_from_session && draft.origin.is_none() {
        return invalid("source_session_id is reserved for archived session drafts");
    }
    if let Some(receipt) = &facts.receipt {
        if receipt.request_hash != draft.request_hash {
            return invalid("Operation id was already used for different content");
        }
        if let Some(revision) = receipt.purged_revision {
            return purged(&receipt.document, revision);
        }
    }
    if facts.transfer.is_some() {
        return Ok(Some(DraftResult::Conflict(None)));
    }
    if let Some(receipt) = &facts.receipt {
        // The hash covers the ID, so this is the draft of the change.
        ensure!(
            receipt.document == mutation.document_id,
            "the receipt of a draft operation names another draft"
        );
        return match (&facts.target, facts.tombstone) {
            (Some(target), _) => Ok(Some(DraftResult::Applied(target.document.clone()))),
            (None, Some(revision)) => purged(&receipt.document, revision),
            (None, None) => bail!("draft operation lost its document"),
        };
    }
    if matches!(mutation.change, DraftChange::Create { .. })
        && let Some(revision) = facts.tombstone
    {
        return purged(&mutation.document_id, revision);
    }
    if matches!(mutation.change, DraftChange::Restore)
        && let Some(Stored { document, origin }) = &facts.target
        && document.deleted
        && document.revision == mutation.expected_revision
        && has_unrepresented_acp_blocks(
            origin.raw_content_json.as_deref(),
            &document.body,
            &document.attachments,
        )
    {
        return invalid(
            "This session draft contains session-only attachments (such as resource links). Use \"Restore to session\" instead.",
        );
    }
    Ok(None)
}

/// Decide a change with the rules of today, in the same order.
///
/// # Errors
/// When the ledger contradicts itself.
pub fn decide(facts: Facts, draft: &Draft, now_ms: i64) -> Result<(DraftResult, Option<Changed>)> {
    if let Some(answer) = answered(&facts, draft)? {
        return Ok((answer, None));
    }
    let mut heads = facts.heads;
    if let Some(target) = &facts.target
        && let Some(entry) = heads
            .iter_mut()
            .find(|entry| entry.id == target.document.id)
    {
        *entry = target.document.clone();
    }
    let mut mutation = draft.mutation.clone();
    if let DraftChange::Create { parent_id, .. } | DraftChange::Move { parent_id } =
        &mut mutation.change
        && let Some(folder) = parent_id.as_ref().and_then(|id| facts.imports.get(id))
    {
        *parent_id = Some(folder.clone());
    }
    let mut shared: Vec<SessionFolder> = facts
        .folders
        .folders()
        .iter()
        .filter(|folder| visible_to(folder, &draft.owner))
        .cloned()
        .collect();
    let parents: HashMap<_, _> = shared
        .iter()
        .map(|folder| {
            let row = (folder.parent.clone(), folder.trashed_at_ms);
            (folder.id.clone(), row)
        })
        .collect();
    let unknown = |folder: &&SessionFolder| !facts.folders.contains_folder(&folder.id);
    shared.extend(draft.folders.iter().filter(unknown).cloned());
    let mut next = match apply(&heads, &mutation, now_ms, &shared) {
        DraftResult::Applied(next) => next,
        other => return Ok((other, None)),
    };
    let mut folder = None;
    if matches!(mutation.change, DraftChange::Restore) {
        next.parent_id = resolve_live_restore_parent(next.parent_id, &parents, &shared);
        if next.kind == DraftKind::Folder {
            folder = Some(import_folder(
                &facts.folders,
                &facts.imports,
                &draft.owner,
                &next,
            )?);
        }
    }
    let version = facts.target.map(|target| target.document).filter(|old| {
        old.kind == DraftKind::Document
            && (old.body != next.body || old.attachments != next.attachments)
            && keeps_snapshot(now_ms, old.updated_at_ms, facts.newest_version_ms)
    });
    let changed = Changed {
        next: next.clone(),
        // Only a new draft in the Trash has an origin. As today, moving one
        // there later leaves none.
        origin: draft
            .origin
            .clone()
            .filter(|_| next.deleted)
            .unwrap_or_default(),
        version,
        folder,
    };
    Ok((DraftResult::Applied(next), Some(changed)))
}

fn visible_to(folder: &SessionFolder, owner: &str) -> bool {
    folder.owner_user_id.as_deref().is_none_or(|id| id == owner)
}

fn import_folder(
    folders: &SessionFolders,
    imports: &HashMap<String, String>,
    owner: &str,
    next: &DraftDocument,
) -> Result<FolderImport> {
    let parent = next.parent_id.as_ref();
    let parent = parent.map(|id| imports.get(id).unwrap_or(id));
    let live = |id: &&String| {
        let mut folders = folders.folders().iter();
        folders.any(|f| f.id == **id && f.trashed_at_ms.is_none() && visible_to(f, owner))
    };
    let id = folder_id(owner, &next.id)?;
    let new = (!folders.contains_folder(&id)).then(|| SessionFolder {
        id: id.clone(),
        owner_user_id: Some(owner.to_owned()),
        name: next.title.clone(),
        parent: parent.filter(live).cloned(),
        project: None,
        position: folders
            .folders()
            .iter()
            .map(|folder| folder.position)
            .max()
            .unwrap_or(-1)
            + 1,
        defaults: BTreeMap::default(),
        trashed_at_ms: None,
    });
    Ok(FolderImport { id, new })
}

/// The folder that replaces a draft folder of an early release.
fn folder_id(owner: &str, document: &str) -> Result<String> {
    let digest = crate::digest::hex_sha256(&serde_json::to_vec(&(owner, document))?);
    Ok(format!("f-draft-{digest}"))
}

/// Without the texts.
fn head_of(document: &DraftDocument) -> Result<String> {
    let mut head = serde_json::to_value(document)?;
    let fields = head.as_object_mut().context("a draft is no JSON object")?;
    fields.remove("body");
    fields.remove("attachments");
    Ok(serde_json::to_string(&head)?)
}

fn put(tx: &CoreTx<'_, LibraryTables>, owner: &str, stored: &Stored) -> Result<()> {
    let Stored { document, origin } = stored;
    ensure!(
        document.deleted == document.trashed_at_ms.is_some(),
        "a draft in the Trash has a time, and no other has one"
    );
    let text = legacy_stored(document);
    tx.prepare_cached(
        "INSERT INTO core_library_documents VALUES(?,?,?,?,?,?,?,?,?)
         ON CONFLICT(owner,id) DO UPDATE SET head=excluded.head,
           trashed_at_ms=excluded.trashed_at_ms,source_session=excluded.source_session,
           raw_content=excluded.raw_content,source_origin=excluded.source_origin,
           source_is_recovery=excluded.source_is_recovery,document=excluded.document",
    )?
    .execute(params![
        owner,
        document.id,
        head_of(&text)?,
        document.trashed_at_ms,
        document.source_session_id,
        origin.raw_content_json,
        origin.source_origin_json,
        origin.is_recovery,
        serde_json::to_string(&text)?,
    ])?;
    Ok(())
}

/// # Errors
/// When a row cannot be written.
pub fn write(
    tx: &CoreTx<'_, LibraryTables>,
    draft: &Draft,
    changed: &Changed,
    now_ms: i64,
) -> Result<()> {
    let (owner, id) = (draft.owner.as_str(), changed.next.id.as_str());
    if let Some(version) = &changed.version {
        put_version(tx, owner, version)?;
        tx.execute(
            "DELETE FROM core_library_document_history
             WHERE owner=?1 AND document=?2 AND revision NOT IN (
                 SELECT revision FROM core_library_document_history
                 WHERE owner=?1 AND document=?2 ORDER BY revision DESC LIMIT ?3)",
            params![owner, id, HISTORY_LIMIT],
        )?;
    }
    put(
        tx,
        owner,
        &Stored {
            document: changed.next.clone(),
            origin: changed.origin.clone(),
        },
    )?;
    if let Some(folder) = &changed.folder {
        if let Some(new) = &folder.new {
            folders::upsert(tx, new, now_ms)?;
        }
        tx.execute(
            "INSERT INTO core_library_folder_imports VALUES(?,?,?)
             ON CONFLICT(owner,document) DO NOTHING",
            [owner, id, &folder.id],
        )?;
    }
    tx.execute(
        "INSERT INTO core_library_document_receipts VALUES(?,?,?,?,NULL)",
        [owner, &draft.mutation.operation_id, &draft.request_hash, id],
    )?;
    Ok(())
}

fn put_version(tx: &CoreTx<'_, LibraryTables>, owner: &str, version: &DraftDocument) -> Result<()> {
    tx.execute(
        "INSERT INTO core_library_document_history VALUES(?,?,?,?)",
        params![
            owner,
            version.id,
            version.revision,
            serde_json::to_string(&legacy_stored(version))?
        ],
    )?;
    Ok(())
}

/// Move the drafts out of folders that a change of `owner` removes. Those of a
/// folder that was in the Trash go to the Trash themselves. `before` has the
/// parent and Trash time of each folder.
///
/// # Errors
/// When a row cannot be read or written.
pub(super) fn leave_removed(
    tx: &CoreTx<'_, LibraryTables>,
    owner: Option<&str>,
    before: &[(String, Option<String>, Option<i64>)],
    after: &[SessionFolder],
) -> Result<()> {
    let removed = Removed::new(before.iter().cloned(), after);
    if removed.is_empty() {
        return Ok(());
    }
    for (user, head) in all_heads(tx, owner)? {
        if head.kind != DraftKind::Document {
            continue;
        }
        let Some((parent, trashed_at)) = removed.leave(head.parent_id.as_deref()) else {
            continue;
        };
        let mut draft = stored(tx, &user, &head.id)?.context("a draft lost its text")?;
        let document = &mut draft.document;
        document.parent_id = parent;
        document.revision += 1;
        document.metadata_revision += 1;
        if let Some(at) = trashed_at
            && !document.deleted
        {
            document.deleted = true;
            document.trashed_at_ms = Some(at);
        }
        put(tx, &user, &draft)?;
    }
    Ok(())
}

/// Every draft outside the Trash with its owner, without its text.
///
/// # Errors
/// When the ledger cannot be read.
pub fn live_heads(db: &Connection) -> Result<Vec<(String, DraftDocument)>> {
    let mut heads = all_heads(db, None)?;
    heads.retain(|(_, head)| !head.deleted);
    Ok(heads)
}

/// Store the new folder of a draft, as in `head`. Its text stays.
///
/// # Errors
/// When the row cannot be read or written.
pub(super) fn move_draft(
    tx: &CoreTx<'_, LibraryTables>,
    owner: &str,
    head: &DraftDocument,
) -> Result<()> {
    let mut draft = stored(tx, owner, &head.id)?.context("a draft lost its text")?;
    let document = &mut draft.document;
    document.parent_id.clone_from(&head.parent_id);
    document.revision = head.revision;
    document.metadata_revision = head.metadata_revision;
    document.updated_at_ms = head.updated_at_ms;
    put(tx, owner, &draft)
}

/// Heads with their owner, of one owner or of all.
fn all_heads(db: &Connection, owner: Option<&str>) -> Result<Vec<(String, DraftDocument)>> {
    Ok(db
        .prepare_cached(
            "SELECT head,trashed_at_ms,source_session,owner FROM core_library_documents
             WHERE ?1 IS NULL OR owner=?1 ORDER BY owner,id",
        )?
        .query_map([owner], |row| Ok((row.get(3)?, with_trash(row)?)))?
        .collect::<Result<_, _>>()?)
}

/// Delete a draft with its versions for ever. Its receipts and a tombstone
/// stay, so that no late request brings it back. Returns the last revision.
pub(super) fn purge(
    tx: &CoreTx<'_, LibraryTables>,
    owner: &str,
    id: &str,
    now_ms: i64,
    restore: Option<&Restore>,
) -> Result<i64> {
    let draft = stored(tx, owner, id)?.context("no such draft")?;
    let revision = draft.document.revision + 1;
    tx.execute(
        "UPDATE core_library_document_receipts SET purged_revision=?
         WHERE owner=? AND document=? AND purged_revision IS NULL",
        params![revision, owner, id],
    )?;
    tx.execute(
        "INSERT INTO core_library_document_tombstones VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            owner,
            id,
            revision,
            now_ms,
            restore.map(|r| &r.operation),
            restore.map(|r| &r.row),
            restore.map(|r| &r.session),
            restore.map(|r| r.expected_revision),
            restore.map(|r| r.expected_trashed_at_ms),
        ],
    )?;
    tx.execute(
        "DELETE FROM core_library_document_history WHERE owner=? AND document=?",
        [owner, id],
    )?;
    tx.execute(
        "DELETE FROM core_library_documents WHERE owner=? AND id=?",
        [owner, id],
    )?;
    Ok(revision)
}

/// Read pending transfers without handing a ledger connection to the caller.
///
/// # Errors
/// When the ledger cannot be read.
pub fn pending_transfers(ledger: &crate::actor_ledger::Ledger) -> Result<Vec<Transfer>> {
    crate::ledger::readers::read(ledger, transfers)
}
