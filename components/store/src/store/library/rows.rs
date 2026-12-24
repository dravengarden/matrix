//! The library in the Home ledger: rows that only the `library` actor writes,
//! in the commit of its own turn.
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::documents::{Began, Named, Restore};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    session_folders::SessionFolder,
    store::draft_documents::{DraftResult, FolderTrashOnlyReceiptPayload, PurgeDraftTarget},
};

pub struct LibraryTables;

impl CoreTables for LibraryTables {
    const NAME: &'static str = "library";
    const STEPS: &'static [&'static str] = &[
        "
        -- `value` is the JSON list of all keys, first to last.
        CREATE TABLE core_library_orders(
            list TEXT NOT NULL CHECK(list IN ('sessions','workspace')),
            owner TEXT NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY(list, owner)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the orders.
        CREATE TABLE core_library_orders_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            lists INTEGER NOT NULL,
            digest TEXT NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    ",
        "
        CREATE TABLE core_library_folders(
            id TEXT PRIMARY KEY,
            owner TEXT,
            name TEXT NOT NULL,
            parent TEXT,
            project TEXT,
            position INTEGER NOT NULL,
            -- JSON. It can have fields of a later release.
            defaults TEXT NOT NULL,
            trashed_at_ms INTEGER,
            revision INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        ) STRICT;
        -- Sessions that a user has put somewhere. An empty folder is the top
        -- level; a session without a row follows its project.
        CREATE TABLE core_library_places(
            session TEXT PRIMARY KEY,
            folder TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_library_folders_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            folders INTEGER NOT NULL,
            places INTEGER NOT NULL,
            -- Folders whose parent did not exist; now at the top level.
            orphans INTEGER NOT NULL,
            digest TEXT NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    ",
        "
        CREATE TABLE core_library_operations(
            id TEXT PRIMARY KEY,
            phase TEXT NOT NULL CHECK(phase IN ('open','final','aborted')),
            -- JSON: the folders and every session that moves.
            request TEXT NOT NULL,
            recorded_at_ms INTEGER NOT NULL,
            ended_at_ms INTEGER
        ) STRICT;
        CREATE UNIQUE INDEX core_library_operations_open
            ON core_library_operations(phase) WHERE phase='open';
    ",
        "
        CREATE TABLE core_library_documents(
            owner TEXT NOT NULL,
            id TEXT NOT NULL,
            -- JSON of the document without its text and attachments.
            head TEXT NOT NULL,
            -- Set exactly while it is in the Trash.
            trashed_at_ms INTEGER,
            source_session TEXT,
            raw_content TEXT,
            source_origin TEXT,
            source_is_recovery INTEGER NOT NULL,
            -- JSON of all of it. Last, so that lists need not read past it.
            document TEXT NOT NULL,
            PRIMARY KEY(owner, id)
        ) STRICT;
        CREATE TABLE core_library_document_history(
            owner TEXT NOT NULL,
            document TEXT NOT NULL,
            revision INTEGER NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY(owner, document, revision)
        ) STRICT;
        CREATE TABLE core_library_document_receipts(
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            request_hash TEXT NOT NULL,
            document TEXT NOT NULL,
            -- Set once the document was deleted for ever.
            purged_revision INTEGER,
            PRIMARY KEY(owner, operation)
        ) STRICT;
        CREATE INDEX core_library_document_receipts_document
            ON core_library_document_receipts(owner, document);
        CREATE TABLE core_library_document_tombstones(
            owner TEXT NOT NULL,
            document TEXT NOT NULL,
            revision INTEGER NOT NULL,
            purged_at_ms INTEGER NOT NULL,
            -- Set if the draft went back into its session.
            restore_operation TEXT,
            restored_row TEXT,
            restore_session TEXT,
            restore_expected_revision INTEGER,
            restore_expected_trashed_at_ms INTEGER,
            PRIMARY KEY(owner, document)
        ) STRICT;
        -- Draft folders of early releases, and the folders that replaced them.
        CREATE TABLE core_library_folder_imports(
            owner TEXT NOT NULL,
            document TEXT NOT NULL,
            folder TEXT NOT NULL,
            PRIMARY KEY(owner, document)
        ) STRICT;
        -- Open moves of a draft between its session and the Trash.
        CREATE TABLE core_library_transfers(
            id TEXT NOT NULL PRIMARY KEY,
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            session TEXT NOT NULL UNIQUE,
            document TEXT NOT NULL,
            row_key TEXT NOT NULL,
            -- JSON of a restore; empty on the way into the Trash.
            restore TEXT,
            recorded_at_ms INTEGER NOT NULL,
            UNIQUE(owner, operation),
            UNIQUE(owner, document)
        ) STRICT;
    ",
        "
        -- Folders that went into the Trash alone, and what moved up instead.
        CREATE TABLE core_library_receipts(
            id TEXT PRIMARY KEY,
            -- JSON of what an undo needs.
            payload TEXT NOT NULL,
            undone_at_ms INTEGER
        ) STRICT;
        -- Folders on their way out, while their pinned documents are cleared.
        CREATE TABLE core_library_removals(
            id TEXT PRIMARY KEY,
            phase TEXT NOT NULL CHECK(phase IN ('open','final','aborted')),
            -- JSON of what was asked for.
            request TEXT NOT NULL,
            -- JSON: the owner of the pins and the ID of each folder.
            folders TEXT NOT NULL,
            attempts INTEGER NOT NULL,
            -- For the user, if nothing was removed.
            reason TEXT,
            recorded_at_ms INTEGER NOT NULL,
            ended_at_ms INTEGER
        ) STRICT;
        CREATE INDEX core_library_removals_open
            ON core_library_removals(recorded_at_ms) WHERE phase='open';
        -- Present once this ledger, and not the main Store, has the drafts and
        -- these receipts. It is written together with the folders.
        CREATE TABLE core_library_drafts_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            documents INTEGER NOT NULL,
            versions INTEGER NOT NULL,
            operations INTEGER NOT NULL,
            tombstones INTEGER NOT NULL,
            folder_receipts INTEGER NOT NULL,
            digest TEXT NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    ",
        "
        -- Agents that are replaced or archived. An open one holds the folders.
        CREATE TABLE core_library_agent_changes(
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            -- 'ended' changed no folder.
            phase TEXT NOT NULL CHECK(phase IN ('open','final','ended')),
            digest TEXT NOT NULL,
            -- JSON: the Agent, and the chosen folders with their revisions.
            request TEXT NOT NULL,
            recorded_at_ms INTEGER NOT NULL,
            ended_at_ms INTEGER,
            PRIMARY KEY(owner, operation)
        ) STRICT;
        CREATE UNIQUE INDEX core_library_agent_changes_open
            ON core_library_agent_changes(phase) WHERE phase='open';
    ",
        "
        -- Sessions in the Trash, as the main Store has them too. Only to compare
        -- both after one of them came back from a backup.
        CREATE TABLE core_library_trashed(
            session TEXT PRIMARY KEY,
            at_ms INTEGER NOT NULL,
            -- 1 if only one side had it there: nothing deletes it.
            kept INTEGER NOT NULL CHECK(kept IN (0,1))
        ) STRICT;
    ",
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum List {
    /// All sessions of the Home, oldest first. Its owner is empty.
    Sessions,
    /// The mixed sidebar items of one user, as shown.
    Workspace,
}

impl List {
    const fn code(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Workspace => "workspace",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub list: List,
    pub owner: String,
}

impl Key {
    pub(super) fn sessions() -> Self {
        Self {
            list: List::Sessions,
            owner: String::new(),
        }
    }

    pub(super) fn workspace(owner: &str) -> Self {
        Self {
            list: List::Workspace,
            owner: owner.into(),
        }
    }
}

/// A command for the `library` actor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Replace a whole list. The last one wins.
    SetOrder {
        key: Key,
        keys: Vec<String>,
    },
    /// Change the folders, or the places of sessions.
    Folders(super::folders::Change),
    /// Store what the Hub has decided: all folders of some owners, and places of
    /// sessions. It can be repeated.
    Put {
        owners: Vec<(Option<String>, Vec<SessionFolder>)>,
        places: Vec<(String, Option<String>)>,
    },
    /// Sessions that went into the Trash without folders, or came out of it.
    Mark {
        marks: super::marks::Marks,
    },
    /// These sessions no longer exist.
    Forget {
        sessions: Vec<String>,
    },
    /// Hold the folders for a move into the Trash or out of it.
    Record {
        operation: String,
        request: super::trash::Request,
    },
    /// End the move: carry it out, or give it up.
    Decide {
        operation: String,
        commit: bool,
    },
    /// Move only a folder into the Trash. What it holds moves up.
    TrashFolderOnly(super::folder_only::Request),
    UndoFolderOnly(super::folder_only::Undo),
    /// Delete these drafts of the Trash for ever, all or none.
    PurgeDrafts {
        owner: String,
        targets: Vec<PurgeDraftTarget>,
    },
    /// Delete a draft that has been in the Trash since exactly then.
    PurgeExpiredDraft {
        owner: String,
        document: String,
        trashed_at_ms: i64,
    },
    /// Remove folders for ever, live ones or those of the Trash.
    Removal(super::removal::Step),
    /// Hold the folders while an Agent is replaced or archived.
    Agent(super::agents::Step),
    /// Change a draft. Its text comes beside the command.
    Draft(Named),
    /// Turn live draft folders of early releases into folders of the sidebar, as
    /// each start does.
    ImportDraftFolders,
    /// Hide a new draft until its row has left the session. The caller makes a
    /// new `transfer` ID for each attempt.
    ArchiveDraft {
        transfer: String,
        draft: Named,
        session: String,
        row_key: String,
    },
    /// Hide a draft until its row is in the session.
    RestoreDraft {
        transfer: String,
        restore: Restore,
    },
    /// End such a move as the session has decided. It changes nothing unless
    /// this attempt is open.
    EndTransfer {
        transfer: String,
        owner: String,
        operation: String,
        commit: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Stored,
    Unchanged,
    /// The operation was carried out, now or earlier.
    Final,
    Aborted,
    Draft {
        result: Box<DraftResult>,
        /// A draft folder that came back as a folder.
        folder: Option<Box<SessionFolder>>,
    },
    Transfer(Began),
    /// The folders that an import has made.
    DraftFolders(Vec<SessionFolder>),
    PurgedDrafts(super::purge::Purged),
    Removal(super::removal::Answer),
    Agent(super::agents::Answer),
    FolderOnly {
        receipt: Box<FolderTrashOnlyReceiptPayload>,
        /// The drafts that moved, without their texts.
        drafts: super::folder_only::Moved,
    },
}

/// The stored list.
///
/// # Errors
/// When the ledger cannot be read, or does not have the orders.
pub fn order(db: &Connection, key: &Key) -> Result<Option<String>> {
    ensure!(moved(db)?, "the orders are not in this ledger");
    Ok(db
        .query_row(
            "SELECT value FROM core_library_orders WHERE list=? AND owner=?",
            [key.list.code(), &key.owner],
            |row| row.get(0),
        )
        .optional()?)
}

/// # Errors
/// When the row cannot be written.
pub fn set_order(tx: &CoreTx<'_, LibraryTables>, key: &Key, value: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO core_library_orders VALUES(?,?,?)
         ON CONFLICT(list, owner) DO UPDATE SET value=excluded.value",
        [key.list.code(), &key.owner, value],
    )?;
    Ok(())
}

/// Whether this ledger has the orders. False too if the tables are missing.
///
/// # Errors
/// When the ledger cannot be read.
pub(super) fn moved(db: &Connection) -> Result<bool> {
    let installed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='table' AND name='core_library_orders_moved')",
        [],
        |row| row.get(0),
    )?;
    Ok(installed
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_library_orders_moved)",
            [],
            |row| row.get(0),
        )?)
}

/// Every list with its stored text, by key.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(super) struct Orders(pub Vec<(Key, String)>);

impl Orders {
    pub(super) fn read(db: &Connection) -> Result<Self> {
        let mut query = db.prepare("SELECT list,owner,value FROM core_library_orders")?;
        let rows = query
            .query_map([], |row| {
                let list = match row.get::<_, String>(0)?.as_str() {
                    "sessions" => List::Sessions,
                    _ => List::Workspace,
                };
                let owner = row.get(1)?;
                Ok((Key { list, owner }, row.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::sorted(rows))
    }

    pub(super) fn sorted(mut rows: Vec<(Key, String)>) -> Self {
        rows.sort();
        Self(rows)
    }

    /// Store these lists unchanged, compare them, and take over the orders.
    pub(super) fn import(&self, tx: &CoreTx<'_, LibraryTables>, at_ms: i64) -> Result<()> {
        ensure!(
            Self::read(tx)? == Self::default(),
            "the ledger already has orders"
        );
        for (key, value) in &self.0 {
            set_order(tx, key, value)?;
        }
        ensure!(Self::read(tx)? == *self, "the imported orders differ");
        tx.execute(
            "INSERT INTO core_library_orders_moved VALUES(1,?,?,?)",
            params![
                self.0.len(),
                crate::digest::hex_sha256(&serde_json::to_vec(self)?),
                at_ms
            ],
        )?;
        Ok(())
    }
}
