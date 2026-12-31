//! Existing Drafts wire model and revision rules from the original store.
//! Shared folders retain Trash state so a restore can find the nearest live parent.
use super::Folder;
use serde::{Deserialize, Serialize};

const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
/// Recovery snapshots per document.
pub(super) const HISTORY_LIMIT: i64 = 30;
/// Snapshot spacing, as Obsidian's File recovery: autosave writes every few
/// hundred milliseconds of typing, so a snapshot per write would leave only
/// the last minute in the history.
const HISTORY_INTERVAL_MS: i64 = 5 * 60 * 1000;

/// Whether the content a write replaces becomes a recovery snapshot: the
/// first one, one that rested unchanged for an interval (the text before an
/// editing session resumed), or one an interval after the newest snapshot
/// (periodic snapshots while writing continuously).
pub(super) fn keeps_snapshot(now: i64, replaced_at: i64, newest_snapshot_at: Option<i64>) -> bool {
    newest_snapshot_at.is_none_or(|newest| {
        now - replaced_at >= HISTORY_INTERVAL_MS || replaced_at - newest >= HISTORY_INTERVAL_MS
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DraftDocument {
    pub id: String,
    pub kind: DraftKind,
    pub title: String,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<serde_json::Value>,
    pub revision: i64,
    pub body_revision: i64,
    pub metadata_revision: i64,
    pub updated_at_ms: i64,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DraftKind {
    Document,
    Folder,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DraftChange {
    Create {
        kind: DraftKind,
        title: String,
        parent_id: Option<String>,
        body: String,
        #[serde(default)]
        attachments: Vec<serde_json::Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        trashed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_session_id: Option<String>,
    },
    Write {
        body: String,
        #[serde(default)]
        attachments: Vec<serde_json::Value>,
    },
    /// A text edit that retains attachments, including on idempotent replay.
    WriteText {
        body: String,
    },
    Rename {
        title: String,
    },
    Move {
        parent_id: Option<String>,
    },
    Trash,
    Restore,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DraftMutation {
    pub operation_id: String,
    pub document_id: String,
    pub expected_revision: i64,
    pub change: DraftChange,
}

/// One recovery snapshot without its content: what the History list shows
/// before the user opens a version.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct DraftSnapshotSummary {
    pub revision: i64,
    pub body_revision: i64,
    pub updated_at_ms: i64,
    pub characters: usize,
    pub attachments: usize,
    /// The opening of the text, enough to recognize a version.
    pub preview: String,
}

const SNAPSHOT_PREVIEW_CHARS: usize = 160;

impl From<&DraftDocument> for DraftSnapshotSummary {
    fn from(document: &DraftDocument) -> Self {
        Self {
            revision: document.revision,
            body_revision: document.body_revision,
            updated_at_ms: document.updated_at_ms,
            characters: document.body.chars().count(),
            attachments: document.attachments.len(),
            preview: document.body.chars().take(SNAPSHOT_PREVIEW_CHARS).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftResult {
    Applied(DraftDocument),
    Conflict(Option<DraftDocument>),
    Invalid(String),
    Purged { id: String, revision: i64 },
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn normalized_title(title: &str) -> Option<String> {
    let title = title.trim();
    (!title.is_empty() && title.chars().count() <= 160 && !title.chars().any(char::is_control))
        .then(|| title.to_owned())
}

fn apply_create(
    next: &mut DraftDocument,
    entries: &[DraftDocument],
    shared: &[Folder],
    now: i64,
    change: &DraftChange,
) -> Result<(), String> {
    let DraftChange::Create {
        kind,
        title,
        parent_id,
        body,
        attachments,
        trashed,
        source_session_id,
    } = change
    else {
        return Ok(());
    };
    if entries.len() >= MAX_ENTRIES {
        return Err("Draft library is full".to_owned());
    }
    if source_session_id.as_deref().is_some_and(|id| !valid_id(id)) {
        return Err("Invalid source session".to_owned());
    }
    next.kind = *kind;
    next.title.clone_from(title);
    next.parent_id = if *trashed {
        nearest_live_parent(parent_id.as_deref(), entries, shared)
    } else {
        parent_id.clone()
    };
    next.body.clone_from(body);
    next.attachments.clone_from(attachments);
    next.deleted = *trashed;
    next.trashed_at_ms = trashed.then_some(now);
    next.source_session_id.clone_from(source_session_id);
    next.body_revision = 1;
    next.metadata_revision = 1;
    Ok(())
}

pub(super) fn apply(
    entries: &[DraftDocument],
    mutation: &DraftMutation,
    now: i64,
    shared: &[Folder],
) -> DraftResult {
    use DraftChange::{Create, Move, Rename, Restore, Trash, Write, WriteText};
    if !valid_id(&mutation.document_id)
        || !valid_id(&mutation.operation_id)
        || mutation.expected_revision < 0
    {
        return DraftResult::Invalid("Invalid document operation".to_owned());
    }
    let current = entries.iter().find(|d| d.id == mutation.document_id);
    let expected = match (&mutation.change, current) {
        (Create { .. }, _) => 0,
        (Write { .. } | WriteText { .. }, Some(d)) => d.body_revision,
        (Move { .. } | Rename { .. }, Some(d)) => d.metadata_revision,
        (_, Some(d)) => d.revision,
        (_, None) => return DraftResult::Conflict(None),
    };
    if mutation.expected_revision != expected
        || matches!(mutation.change, Create { .. }) && current.is_some()
    {
        return DraftResult::Conflict(current.cloned());
    }
    if current.is_some_and(|d| d.deleted) && !matches!(mutation.change, Restore) {
        return DraftResult::Conflict(current.cloned());
    }
    let mut next = current.cloned().unwrap_or_else(|| DraftDocument {
        id: mutation.document_id.clone(),
        kind: DraftKind::Document,
        title: String::new(),
        parent_id: None,
        body: String::new(),
        attachments: vec![],
        revision: 0,
        body_revision: 0,
        metadata_revision: 0,
        updated_at_ms: now,
        deleted: false,
        trashed_at_ms: None,
        source_session_id: None,
    });
    match &mutation.change {
        Create { .. } => {
            if let Err(err) = apply_create(&mut next, entries, shared, now, &mutation.change) {
                return DraftResult::Invalid(err);
            }
        }
        Write { body, .. } | WriteText { body } => {
            if next.kind != DraftKind::Document {
                return DraftResult::Invalid("Folders have no text".to_owned());
            }
            next.body.clone_from(body);
            if let Write { attachments, .. } = &mutation.change {
                next.attachments.clone_from(attachments);
            }
            next.body_revision += 1;
        }
        Rename { title } => {
            next.title.clone_from(title);
            next.metadata_revision += 1;
        }
        Move { parent_id } => {
            next.parent_id.clone_from(parent_id);
            next.metadata_revision += 1;
        }
        Trash => {
            if entries
                .iter()
                .any(|d| !d.deleted && d.parent_id.as_deref() == Some(&next.id))
            {
                return DraftResult::Invalid(
                    "Move the folder's contents before deleting it".to_owned(),
                );
            }
            next.deleted = true;
            next.trashed_at_ms = Some(now);
        }
        Restore => {
            next.deleted = false;
            next.trashed_at_ms = None;
            next.source_session_id = None;
            let resolved = nearest_live_parent(next.parent_id.as_deref(), entries, shared);
            if resolved != next.parent_id {
                next.parent_id = resolved;
                next.metadata_revision += 1;
            }
        }
    }
    validate_next(entries, next, now, shared)
}

/// Nothing new is filed into Trash (a trashed folder's whole subtree is
/// trashed); a Draft already there may still be edited or moved out.
/// Nearest live ancestor folder (walking past trashed or missing folders).
fn nearest_live_parent(
    parent: Option<&str>,
    entries: &[DraftDocument],
    shared: &[Folder],
) -> Option<String> {
    let mut cursor = parent;
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = cursor {
        if !seen.insert(id) {
            return None;
        }
        if let Some(folder) = shared.iter().find(|f| f.id == id) {
            if folder.trashed_ms.is_some() {
                cursor = folder.parent.as_deref();
                continue;
            }
            return Some(folder.id.clone());
        }
        if let Some(folder) = entries
            .iter()
            .find(|d| d.id == id && d.kind == DraftKind::Folder)
        {
            if !folder.deleted {
                return Some(folder.id.clone());
            }
            cursor = folder.parent_id.as_deref();
            continue;
        }
        return None;
    }
    None
}

fn validate_next(
    entries: &[DraftDocument],
    mut next: DraftDocument,
    now: i64,
    shared: &[Folder],
) -> DraftResult {
    let Some(title) = normalized_title(&next.title) else {
        return DraftResult::Invalid("Use a title of 1–160 characters".to_owned());
    };
    next.title = title;
    if next.body.len() > MAX_BODY
        || next.body.contains('\0')
        || next.kind == DraftKind::Folder && !next.body.is_empty()
    {
        return DraftResult::Invalid("Document text is invalid or exceeds 2 MiB".to_owned());
    }
    if next.attachments.len() > 100
        || serde_json::to_vec(&next.attachments).map_or(true, |v| v.len() > 8 * 1024 * 1024)
        || next.attachments.iter().any(|a| {
            a.get("id")
                .and_then(serde_json::Value::as_str)
                .is_none_or(|id| !valid_id(id))
                || a.get("pending").and_then(serde_json::Value::as_bool) == Some(true)
        })
    {
        return DraftResult::Invalid(
            "Attachments are invalid, unfinished or exceed 8 MiB".to_owned(),
        );
    }
    let mut parent = next.parent_id.as_deref();
    let mut ancestors = std::collections::HashSet::new();
    while let Some(id) = parent {
        if id == next.id || !ancestors.insert(id) {
            return DraftResult::Invalid("A folder cannot be moved inside itself".to_owned());
        }
        if let Some(folder) = shared.iter().find(|folder| folder.id == id) {
            if folder.trashed_ms.is_some()
                && !entries
                    .iter()
                    .any(|old| old.id == next.id && old.parent_id == next.parent_id)
            {
                return DraftResult::Invalid("Restore the folder first".to_owned());
            }
            parent = folder.parent.as_deref();
            continue;
        }
        let Some(folder) = entries
            .iter()
            .find(|d| d.id == id && !d.deleted && d.kind == DraftKind::Folder)
        else {
            return DraftResult::Invalid("The destination folder is unavailable".to_owned());
        };
        parent = folder.parent_id.as_deref();
    }
    next.revision += 1;
    next.updated_at_ms = now;
    DraftResult::Applied(next)
}
