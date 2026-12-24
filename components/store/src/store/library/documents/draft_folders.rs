//! Draft folders of early releases that are not in the Trash become folders of
//! the sidebar at a start. The rules are those of
//! [`integrate_draft_folders`](crate::store::Store::integrate_draft_folders).
use std::collections::{BTreeMap, HashMap};

use anyhow::{Context as _, Result, ensure};

use super::{
    Connection, CoreTx, DraftKind, LibraryTables, Origin, SessionFolder, VISIBLE, all_heads,
    folder_id, folders, put, stored,
};

/// The new folders, and the drafts that move into one.
pub struct Import {
    /// With the draft that each folder replaces.
    folders: Vec<(String, SessionFolder)>,
    /// Owner, draft and its new folder.
    drafts: Vec<(String, String, String)>,
}

impl Import {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.drafts.is_empty()
    }

    #[must_use]
    pub fn folders(&self) -> Vec<SessionFolder> {
        let folders = self.folders.iter();
        folders.map(|(_, folder)| folder.clone()).collect()
    }
}

fn pairs(db: &Connection, query: &str) -> Result<Vec<(String, String)>> {
    Ok(db
        .prepare_cached(query)?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

/// # Errors
/// When the ledger cannot be read, or has such a folder without its import.
pub fn plan(db: &Connection) -> Result<Import> {
    let heads = all_heads(db, None)?;
    let mut replaced = HashMap::new();
    for (owner, head) in &heads {
        if head.kind == DraftKind::Folder && !head.deleted {
            replaced.insert((owner, &head.id), folder_id(owner, &head.id)?);
        }
    }
    let mut import = Import {
        folders: Vec::new(),
        drafts: Vec::new(),
    };
    if replaced.is_empty() {
        return Ok(import);
    }
    let known = pairs(db, "SELECT owner,document FROM core_library_folder_imports")?;
    // One that is on its way to a session waits for the next start.
    let visible = pairs(
        db,
        &format!("SELECT owner,id FROM core_library_documents d WHERE {VISIBLE}"),
    )?;
    let tree = folders::read(db)?.tree()?;
    let positions = tree.folders().iter().map(|folder| folder.position);
    let mut position = positions.max().unwrap_or(0);
    for (owner, head) in &heads {
        let parent = head.parent_id.as_ref();
        let parent = parent.and_then(|parent| replaced.get(&(owner, parent)));
        let key = (owner.clone(), head.id.clone());
        match (replaced.get(&(owner, &head.id)), parent) {
            (Some(id), _) if !known.contains(&key) => {
                ensure!(!tree.contains_folder(id), "a draft folder was imported");
                position += 1;
                let folder = SessionFolder {
                    id: id.clone(),
                    owner_user_id: Some(owner.clone()),
                    name: head.title.clone(),
                    parent: parent.cloned(),
                    project: None,
                    position,
                    defaults: BTreeMap::default(),
                    trashed_at_ms: None,
                };
                import.folders.push((head.id.clone(), folder));
            }
            (None, Some(parent)) if head.kind == DraftKind::Document && visible.contains(&key) => {
                let (owner, id) = key;
                import.drafts.push((owner, id, parent.clone()));
            }
            _ => {}
        }
    }
    Ok(import)
}

/// # Errors
/// When a row cannot be read or written.
pub fn write(tx: &CoreTx<'_, LibraryTables>, import: &Import, now_ms: i64) -> Result<()> {
    for (document, folder) in &import.folders {
        folders::upsert(tx, folder, now_ms)?;
        tx.execute(
            "INSERT INTO core_library_folder_imports VALUES(?,?,?)",
            [
                &folder.owner_user_id,
                &Some(document.clone()),
                &Some(folder.id.clone()),
            ],
        )?;
    }
    for (owner, id, folder) in &import.drafts {
        let mut draft = stored(tx, owner, id)?.context("a draft lost its text")?;
        let document = &mut draft.document;
        document.parent_id = Some(folder.clone());
        document.revision += 1;
        document.metadata_revision += 1;
        if document.deleted {
            // As today: the Trash data belong to the revision before.
            document.trashed_at_ms = Some(now_ms);
            document.source_session_id = None;
            draft.origin = Origin::default();
        }
        put(tx, owner, &draft)?;
    }
    Ok(())
}
