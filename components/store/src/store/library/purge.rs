//! What may be deleted from the Trash for ever. Drafts go in one commit;
//! folders go with a recorded [`super::removal`].
//! Sessions are deleted by their own lifecycle; the library never does that,
//! and it never asks for the deletion of a native conversation.
use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use super::{
    documents,
    folders::{self, Written},
    rows::LibraryTables,
};
use crate::{
    actor_ledger::{Connection, CoreTx},
    session_folders::{FolderActor, SessionFolders},
    store::draft_documents::{DraftDocument, PurgeDraftError, PurgeDraftTarget, valid_id},
};

impl std::fmt::Display for PurgeDraftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Conflict(reason) | Self::Invalid(reason)) = self;
        f.write_str(reason)
    }
}

impl std::error::Error for PurgeDraftError {}

/// Drafts with their last revision.
pub type Purged = Vec<(String, i64)>;

/// What the rules need of one draft.
pub struct Found {
    /// None too while the draft moves between a session and the Trash.
    head: Option<DraftDocument>,
    /// The last revision of one that was deleted for ever.
    gone: Option<i64>,
}

/// # Errors
/// When the ledger cannot be read.
pub fn find<'a>(
    db: &Connection,
    owner: &str,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<String, Found>> {
    ids.into_iter()
        .map(|id| {
            let found = Found {
                head: documents::document(db, owner, id)?,
                gone: documents::tombstone(db, owner, id)?.map(|gone| gone.revision),
            };
            Ok((id.to_owned(), found))
        })
        .collect()
}

pub struct Drafts {
    /// To delete now.
    doomed: Vec<String>,
    /// With those that were deleted before.
    pub purged: Purged,
    /// Whether one is there only because its folder is in the Trash.
    pub by_folder: bool,
}

impl Drafts {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.doomed.is_empty()
    }
}

/// All of the drafts that a user has confirmed, or none.
///
/// # Errors
/// [`PurgeDraftError`] with the reason for the user.
pub fn drafts(
    tree: &SessionFolders,
    owner: &str,
    found: &BTreeMap<String, Found>,
    targets: &[PurgeDraftTarget],
) -> Result<Drafts> {
    let conflict = |reason: &str| PurgeDraftError::Conflict(reason.into());
    let invalid = |reason: &str| PurgeDraftError::Invalid(reason.into());
    let changed = "Draft changed since Trash was opened; refresh and try again";
    if targets.is_empty() || targets.len() > 500 {
        bail!(invalid("Provide between 1 and 500 draft targets"));
    }
    let (mut before, mut now) = (Vec::new(), Vec::new());
    let (mut seen, mut by_folder) = (HashSet::new(), false);
    for target in targets {
        if !valid_id(&target.id) {
            bail!(invalid("Invalid draft id"));
        }
        if !seen.insert(target.id.as_str()) {
            continue;
        }
        let draft = found.get(&target.id);
        let Some(head) = draft.and_then(|draft| draft.head.as_ref()) else {
            let Some(revision) = draft.and_then(|draft| draft.gone) else {
                bail!(conflict(changed));
            };
            before.push((target.id.clone(), revision));
            continue;
        };
        if head.revision != target.expected_revision {
            bail!(conflict(changed));
        }
        let trashed_at = if head.deleted {
            head.trashed_at_ms
        } else {
            by_folder = true;
            let mut folders = tree.folders().iter();
            let parent = folders.find(|folder| {
                head.parent_id.as_ref() == Some(&folder.id)
                    && folder.owner_user_id.as_deref().is_none_or(|id| id == owner)
            });
            parent.and_then(|folder| folder.trashed_at_ms)
        };
        if trashed_at != Some(target.expected_trashed_at_ms) {
            bail!(conflict(
                "Only unchanged items still in Trash can be deleted permanently"
            ));
        }
        now.push((head.id.clone(), head.revision + 1));
    }
    let doomed = now.iter().map(|(id, _)| id.clone()).collect();
    before.extend(now);
    Ok(Drafts {
        doomed,
        purged: before,
        by_folder,
    })
}

/// A draft whose time in the Trash is over. Empty if it is no longer in the
/// Trash since exactly then.
#[must_use]
pub fn expired(found: &BTreeMap<String, Found>, id: &str, trashed_at_ms: i64) -> Drafts {
    let head = found.get(id).and_then(|draft| draft.head.as_ref());
    let head = head.filter(|head| head.deleted && head.trashed_at_ms == Some(trashed_at_ms));
    Drafts {
        doomed: head.iter().map(|head| head.id.clone()).collect(),
        purged: head
            .iter()
            .map(|head| (head.id.clone(), head.revision + 1))
            .collect(),
        by_folder: false,
    }
}

/// # Errors
/// When a row cannot be written.
pub fn delete_drafts(
    tx: &CoreTx<'_, LibraryTables>,
    owner: &str,
    drafts: &Drafts,
    now_ms: i64,
) -> Result<()> {
    for id in &drafts.doomed {
        documents::purge(tx, owner, id, now_ms, None)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folders {
    pub user: Option<String>,
    pub sees_all: bool,
    /// With the exact Trash time that the user has confirmed.
    pub folders: Vec<(String, Option<i64>)>,
    /// The folders that still have a session. Only the Hub knows which exist.
    pub occupied: Vec<String>,
}

pub struct Removed {
    pub folders: Vec<String>,
    pub(super) written: Written,
}

impl Folders {
    /// Whether `stored` is this request, with the times filled in.
    pub(super) fn asks_for(&self, stored: &Self) -> bool {
        let same = |(new, old): (&(String, Option<i64>), &(String, Option<i64>))| {
            new.0 == old.0 && (new.1.is_none() || new.1 == old.1)
        };
        self.user == stored.user
            && self.sees_all == stored.sees_all
            && self.occupied == stored.occupied
            && self.folders.len() == stored.folders.len()
            && self.folders.iter().zip(&stored.folders).all(same)
    }
}

/// Folders that changed, are not in the Trash or still have a session stay.
/// Drafts in a removed folder go to the Trash themselves, as today.
#[must_use]
pub fn folders(mut tree: SessionFolders, request: &Folders) -> Removed {
    let trashed = tree.trashed();
    let unchanged = |(id, at): &&(String, Option<i64>)| {
        at.is_none()
            || trashed
                .iter()
                .any(|folder| folder.id == *id && folder.trashed_at_ms == *at)
    };
    let ids = request.folders.iter().filter(unchanged);
    let ids: Vec<String> = ids.map(|(id, _)| id.clone()).collect();
    let actor = FolderActor {
        user_id: request.user.clone(),
        sees_all: request.sees_all,
    };
    let before = folders::by_owner(&tree);
    let occupied = request.occupied.iter().cloned().collect();
    let (removed, owners) = tree.purge(&actor, &ids, &occupied);
    Removed {
        folders: removed,
        written: Written::changed(&before, &tree, &owners, Vec::new()),
    }
}
