//! Folders and the places of sessions in the Home ledger. Nothing uses them
//! yet. The rules are those of [`SessionFolders`], which the Hub uses too.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::{StorageBackend, Store, documents, rows::LibraryTables, sql};
use crate::{
    actor_ledger::{Connection, CoreTx},
    session_folders::{FolderActor, FolderEffects, SessionFolder, SessionFolders, defaults},
    store::SessionFolderRow,
};

/// One change of a user, as the client sends it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub user: Option<String>,
    pub sees_all: bool,
    pub mutation: String,
    /// The Hub leaves out sessions that do not exist: only it knows them.
    pub args: serde_json::Value,
}

impl Change {
    pub(super) fn actor(&self) -> FolderActor {
        FolderActor {
            user_id: self.user.clone(),
            sees_all: self.sees_all,
        }
    }
}

/// Why a user cannot make a change. Nothing is stored, and the same operation
/// can be tried again.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// A folder row with its stored text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Folder {
    pub id: String,
    pub owner_user_id: Option<String>,
    pub name: String,
    pub parent_id: Option<String>,
    pub project: Option<String>,
    pub position: i64,
    pub defaults_json: String,
    pub trashed_at_ms: Option<i64>,
    pub folder_revision: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Every folder and every explicit place, in the order of their IDs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Contents {
    pub folders: Vec<Folder>,
    /// Session and folder; an empty folder is the top level.
    pub places: Vec<(String, String)>,
}

/// # Errors
/// When a row cannot be read.
pub fn read(db: &Connection) -> Result<Contents> {
    let folders = db
        .prepare(
            "SELECT id,owner,name,parent,project,position,defaults,trashed_at_ms,revision,
                    created_at_ms,updated_at_ms
             FROM core_library_folders ORDER BY id",
        )?
        .query_map([], |row| {
            Ok(Folder {
                id: row.get(0)?,
                owner_user_id: row.get(1)?,
                name: row.get(2)?,
                parent_id: row.get(3)?,
                project: row.get(4)?,
                position: row.get(5)?,
                defaults_json: row.get(6)?,
                trashed_at_ms: row.get(7)?,
                folder_revision: row.get(8)?,
                created_at_ms: row.get(9)?,
                updated_at_ms: row.get(10)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let places = db
        .prepare("SELECT session,folder FROM core_library_places ORDER BY session")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(Contents { folders, places })
}

impl Folder {
    fn parsed(self) -> Result<SessionFolder> {
        SessionFolderRow {
            id: self.id,
            owner_user_id: self.owner_user_id,
            name: self.name,
            parent_id: self.parent_id,
            project: self.project,
            position: self.position,
            defaults_json: self.defaults_json,
            trashed_at_ms: self.trashed_at_ms,
        }
        .into_folder()
    }
}

impl Contents {
    /// The folders in the order in which the main Store lists them.
    ///
    /// # Errors
    /// When the defaults of a folder are not readable.
    pub fn in_order(mut self) -> Result<Vec<SessionFolder>> {
        self.folders.sort_by(|a, b| {
            (a.position, a.created_at_ms, &a.id).cmp(&(b.position, b.created_at_ms, &b.id))
        });
        self.folders.into_iter().map(Folder::parsed).collect()
    }

    /// What the rules work on.
    ///
    /// # Errors
    /// When the defaults of a folder are not readable.
    pub fn tree(self) -> Result<SessionFolders> {
        let mut tree = SessionFolders::default();
        let folders = self.folders.into_iter().map(Folder::parsed);
        tree.set_folders(folders.collect::<Result<_>>()?);
        for (session, folder) in self.places {
            tree.restore_placement(session, folder);
        }
        Ok(tree)
    }

    /// Put each folder whose parent does not exist at the top level, where the
    /// sidebar shows it already. Its position stays. Returns their IDs.
    ///
    /// The main Store has such rows when a folder was removed that held a folder
    /// of another owner: only the rows of the first owner were written.
    fn adopt_orphans(&mut self) -> Vec<String> {
        let known: BTreeSet<String> = self.folders.iter().map(|row| row.id.clone()).collect();
        let mut adopted = Vec::new();
        for row in &mut self.folders {
            if row.parent_id.as_ref().is_some_and(|id| !known.contains(id)) {
                row.parent_id = None;
                adopted.push(row.id.clone());
            }
        }
        adopted
    }

    /// Store these rows, compare them, and take over the folders. All rows
    /// stay as they are, except for folders without their parent: those go to
    /// the top level, and their IDs are returned.
    ///
    /// # Errors
    /// When the ledger has folders already, or the rows differ.
    pub fn import(mut self, tx: &CoreTx<'_, LibraryTables>, at_ms: i64) -> Result<Vec<String>> {
        let adopted = self.adopt_orphans();
        ensure!(
            read(tx)? == Self::default(),
            "the ledger already has folders"
        );
        for row in &self.folders {
            tx.execute(
                "INSERT INTO core_library_folders VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    row.id,
                    row.owner_user_id,
                    row.name,
                    row.parent_id,
                    row.project,
                    row.position,
                    row.defaults_json,
                    row.trashed_at_ms,
                    row.folder_revision,
                    row.created_at_ms,
                    row.updated_at_ms
                ],
            )?;
        }
        for (session, folder) in &self.places {
            tx.execute(
                "INSERT INTO core_library_places VALUES(?,?)",
                [session, folder],
            )?;
        }
        ensure!(read(tx)? == self, "the imported folders differ");
        tx.execute(
            "INSERT INTO core_library_folders_moved VALUES(1,?,?,?,?,?)",
            params![
                self.folders.len(),
                self.places.len(),
                adopted.len(),
                crate::digest::hex_sha256(&serde_json::to_vec(&self)?),
                at_ms
            ],
        )?;
        if !adopted.is_empty() {
            tracing::warn!(
                folders = ?adopted,
                "folders without their parent are now at the top level"
            );
        }
        Ok(adopted)
    }
}

/// What a change writes.
pub struct Written {
    /// All folders of each owner who has a changed one.
    owners: Vec<(Option<String>, Vec<SessionFolder>)>,
    /// Single folders. The others of their owners keep their revision.
    folders: Vec<SessionFolder>,
    places: Vec<(String, Option<String>)>,
}

/// Decide a change with the rules of the Hub. Removing a folder can move a
/// folder of another owner, so the rows of that owner change with it.
///
/// # Errors
/// [`Refused`] with the reason for the user.
pub fn decide(mut tree: SessionFolders, change: &Change) -> Result<Written> {
    let actor = change.actor();
    let before = by_owner(&tree);
    let FolderEffects {
        replaced_owner,
        placements,
    } = tree
        .apply(&actor, &change.mutation, &change.args)
        .map_err(Refused)?;
    Ok(Written::changed(
        &before,
        &tree,
        replaced_owner.as_slice(),
        placements,
    ))
}

impl Written {
    /// What the Hub has decided already.
    #[must_use]
    pub const fn decided(
        owners: Vec<(Option<String>, Vec<SessionFolder>)>,
        places: Vec<(String, Option<String>)>,
    ) -> Self {
        Self {
            owners,
            folders: Vec::new(),
            places,
        }
    }

    /// All folders of each owner who has another one than `before`, and of
    /// `replaced` in any case.
    pub(super) fn changed(
        before: &Owned,
        tree: &SessionFolders,
        replaced: &[Option<String>],
        places: Vec<(String, Option<String>)>,
    ) -> Self {
        let mut after = by_owner(tree);
        after.retain(|id, folders| replaced.contains(id) || before.get(id) != Some(folders));
        // An owner can have removed the last folder.
        for owner in replaced {
            after.entry(owner.clone()).or_default();
        }
        Self {
            owners: after.into_iter().collect(),
            folders: Vec::new(),
            places,
        }
    }

    /// Only the folders that differ from `before`. None is removed.
    pub(super) fn only_changed(
        before: &Owned,
        tree: &SessionFolders,
        places: Vec<(String, Option<String>)>,
    ) -> Self {
        let same = |folder: &&SessionFolder| {
            let owned = before.get(&folder.owner_user_id);
            owned.is_some_and(|owned| owned.contains(folder))
        };
        let changed = tree.folders().iter().filter(|folder| !same(folder));
        Self {
            owners: Vec::new(),
            folders: changed.cloned().collect(),
            places,
        }
    }
}

pub(super) type Owned = BTreeMap<Option<String>, Vec<SessionFolder>>;

pub(super) fn by_owner(tree: &SessionFolders) -> Owned {
    let mut owners = Owned::new();
    for folder in tree.folders() {
        let owner = owners.entry(folder.owner_user_id.clone()).or_default();
        owner.push(folder.clone());
    }
    for folders in owners.values_mut() {
        folders.sort_by(|a, b| a.id.cmp(&b.id));
    }
    owners
}

/// # Errors
/// When a row cannot be written.
pub fn write(tx: &CoreTx<'_, LibraryTables>, written: &Written, now_ms: i64) -> Result<()> {
    for (owner, folders) in &written.owners {
        replace(tx, owner.as_deref(), folders, now_ms)?;
    }
    for folder in &written.folders {
        upsert(tx, folder, now_ms)?;
    }
    for (session, folder) in &written.places {
        match folder {
            Some(folder) => tx.execute(
                "INSERT INTO core_library_places VALUES(?,?)
                 ON CONFLICT(session) DO UPDATE SET folder=excluded.folder",
                [session, folder],
            )?,
            None => forget(tx, session)?,
        };
    }
    Ok(())
}

/// The session is gone, or follows its project again.
///
/// # Errors
/// When the row cannot be removed.
pub fn forget(tx: &CoreTx<'_, LibraryTables>, session: &str) -> Result<usize> {
    Ok(tx.execute("DELETE FROM core_library_places WHERE session=?", [session])?)
}

/// All folders of one owner. Like the trigger of the main Store, this raises
/// the revision of each folder that stays, changed or not: a preview of an
/// Agent replacement was made for the revisions of all of them.
fn replace(
    tx: &CoreTx<'_, LibraryTables>,
    owner: Option<&str>,
    folders: &[SessionFolder],
    now_ms: i64,
) -> Result<()> {
    let stored: Vec<(String, Option<String>, Option<i64>)> = tx
        .prepare("SELECT id,parent,trashed_at_ms FROM core_library_folders WHERE owner IS ?")?
        .query_map([owner], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    documents::leave_removed(tx, owner, &stored, folders)?;
    for (id, ..) in &stored {
        if !folders.iter().any(|folder| folder.id == *id) {
            tx.execute("DELETE FROM core_library_folders WHERE id=?", [id])?;
        }
    }
    for folder in folders {
        upsert(tx, folder, now_ms)?;
    }
    Ok(())
}

pub(super) fn upsert(
    tx: &CoreTx<'_, LibraryTables>,
    folder: &SessionFolder,
    now_ms: i64,
) -> Result<()> {
    let previous: Option<String> = tx
        .query_row(
            "SELECT defaults FROM core_library_folders WHERE id=? AND owner IS ?",
            params![folder.id, folder.owner_user_id],
            |row| row.get(0),
        )
        .optional()?;
    tx.execute(
        "INSERT INTO core_library_folders VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?9)
         ON CONFLICT(id) DO UPDATE SET owner=excluded.owner, name=excluded.name,
             parent=excluded.parent, project=excluded.project,
             position=excluded.position, defaults=excluded.defaults,
             trashed_at_ms=excluded.trashed_at_ms, revision=revision+1,
             updated_at_ms=excluded.updated_at_ms",
        params![
            folder.id,
            folder.owner_user_id,
            folder.name,
            folder.parent,
            folder.project,
            folder.position,
            defaults::stored_json(&folder.defaults, previous.as_deref())?,
            folder.trashed_at_ms,
            now_ms
        ],
    )?;
    Ok(())
}

impl Store {
    /// The folders and places of the main Store, unchanged.
    ///
    /// # Errors
    /// When the Store cannot be read.
    pub async fn main_folders(&self) -> Result<Contents> {
        macro_rules! read {
            ($db:expr, $created:literal, $updated:literal, $deleted:literal) => {
                Contents {
                    folders: sql::query_as(concat!(
                        "SELECT id,owner_user_id,name,parent_id,project,position,defaults_json,\
                         trashed_at_ms,folder_revision,",
                        $created,
                        " AS created_at_ms,",
                        $updated,
                        " AS updated_at_ms FROM session_folders"
                    ))
                    .fetch_all(&$db.pool)
                    .await?,
                    places: sql::query_as(concat!(
                        "SELECT id,folder_id FROM sessions WHERE folder_id IS NOT NULL AND ",
                        $deleted,
                        " IS NULL"
                    ))
                    .fetch_all(&$db.pool)
                    .await?,
                }
            };
        }
        let mut contents = match &self.backend {
            StorageBackend::Postgres(db) => read!(
                db,
                "(EXTRACT(EPOCH FROM created_at)*1000)::BIGINT",
                "(EXTRACT(EPOCH FROM updated_at)*1000)::BIGINT",
                "deleted_at"
            ),
            StorageBackend::Sqlite(db) => {
                read!(db, "created_at_ms", "updated_at_ms", "deleted_at_ms")
            }
        };
        // The order of a database can depend on its locale.
        contents.folders.sort_by(|a, b| a.id.cmp(&b.id));
        contents.places.sort();
        Ok(contents)
    }
}
