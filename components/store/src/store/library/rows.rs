//! The library in the Home ledger: rows that only the `library` actor writes,
//! in the commit of its own turn.
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::actor_ledger::{Connection, CoreTables, CoreTx};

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
    SetOrder { key: Key, keys: Vec<String> },
    /// Change the folders, or the places of sessions.
    Folders(super::folders::Change),
    /// These sessions no longer exist.
    Forget { sessions: Vec<String> },
    /// Hold the folders for a move into the Trash or out of it.
    Record {
        operation: String,
        request: super::trash::Request,
    },
    /// End the move: carry it out, or give it up.
    Decide { operation: String, commit: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Stored,
    Unchanged,
    /// The operation was carried out, now or earlier.
    Final,
    Aborted,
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
