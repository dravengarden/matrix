//! The preferences of all owners in the Home ledger: rows that only an
//! owner's actor writes, in the commit of its own turn.
use super::{PreferenceChange, Preferences, rules::Authority, session_supervisor::OptIn};
use crate::actor_ledger::{Connection, CoreTables, CoreTx};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

pub struct PreferenceTables;

impl CoreTables for PreferenceTables {
    const NAME: &'static str = "preferences";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_preferences_documents(
            owner TEXT NOT NULL,
            scope TEXT NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY(owner, scope)
        ) STRICT;
        CREATE INDEX core_preferences_by_scope ON core_preferences_documents(scope, owner);
        -- The receipts of the API. They are kept for ever, as before.
        CREATE TABLE core_preferences_operations(
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            request_hash TEXT NOT NULL,
            result TEXT NOT NULL,
            PRIMARY KEY(owner, operation)
        ) STRICT;
        -- Rows a committed write still owes the main Store.
        CREATE TABLE core_preferences_owed(
            owner TEXT NOT NULL,
            operation TEXT NOT NULL,
            rows TEXT NOT NULL,
            PRIMARY KEY(owner, operation)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has the domain.
        CREATE TABLE core_preferences_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            documents INTEGER NOT NULL,
            operations INTEGER NOT NULL,
            digest TEXT NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

/// What an approved or recorded change also writes in the main Store.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Owed {
    pub approval: Option<Approval>,
    pub audit: Option<Audit>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub proof_id: String,
    pub digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub digest: String,
    pub actor: String,
    pub privileged: bool,
    pub accepted_ms: i64,
    pub projection: String,
    pub proof_id: Option<String>,
}

/// A command for one owner's actor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Write(Box<Write>),
    /// Choices for the Session supervisor, without a receipt.
    OptIn(OptIn),
    /// The main Store has what this operation owed it.
    Settled {
        operation: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub operation: String,
    /// Digest of `change` as the receipt keeps it.
    pub request_hash: String,
    pub change: PreferenceChange,
    pub authority: Authority,
    pub owed: Option<Owed>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Stored(Preferences),
    Settled,
    /// There was nothing to change.
    Unchanged,
    /// The stored preferences are not what the caller decided on. Nothing was
    /// written; read them again.
    Stale,
}

/// The committed rows a write depends on.
pub struct Facts {
    pub known_operation: bool,
    pub document: Option<String>,
}

/// # Errors
/// When the ledger cannot be read, or does not have the preferences.
pub fn facts(db: &Connection, owner: &str, scope: &str, operation: Option<&str>) -> Result<Facts> {
    let moved: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_preferences_moved)",
        [],
        |row| row.get(0),
    )?;
    ensure!(moved, "the preferences are not in this ledger");
    Ok(Facts {
        known_operation: db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_preferences_operations WHERE owner=? AND operation=?)",
            params![owner, operation],
            |row| row.get(0),
        )?,
        document: db
            .query_row(
                "SELECT value FROM core_preferences_documents WHERE owner=? AND scope=?",
                [owner, scope],
                |row| row.get(0),
            )
            .optional()?,
    })
}

/// # Errors
/// When the row cannot be written.
pub fn store_document(
    tx: &CoreTx<'_, PreferenceTables>,
    owner: &str,
    scope: &str,
    encoded: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_preferences_documents VALUES(?,?,?)
         ON CONFLICT(owner, scope) DO UPDATE SET value=excluded.value",
        [owner, scope, encoded],
    )?;
    Ok(())
}

/// Store the outcome of `write`. A known operation fails the whole turn.
///
/// # Errors
/// When a row cannot be written.
pub fn store(
    tx: &CoreTx<'_, PreferenceTables>,
    owner: &str,
    write: &Write,
    encoded: &str,
) -> Result<()> {
    store_document(tx, owner, &write.change.scope, encoded)?;
    tx.execute(
        "INSERT INTO core_preferences_operations VALUES(?,?,?,?)",
        params![owner, write.operation, write.request_hash, encoded],
    )?;
    if let Some(owed) = &write.owed {
        tx.execute(
            "INSERT INTO core_preferences_owed VALUES(?,?,?)",
            params![owner, write.operation, serde_json::to_string(owed)?],
        )?;
    }
    Ok(())
}

/// # Errors
/// When the row cannot be removed.
pub fn settled(tx: &CoreTx<'_, PreferenceTables>, owner: &str, operation: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM core_preferences_owed WHERE owner=? AND operation=?",
        [owner, operation],
    )?;
    Ok(())
}

/// All rows of the domain, in a fixed order.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Domain {
    /// Owner, scope and value.
    pub documents: Vec<(String, String, String)>,
    /// Owner, operation, request hash and result.
    pub operations: Vec<(String, String, String, String)>,
}

impl Domain {
    /// Byte order, whatever collation the main Store sorts by.
    pub fn sort(&mut self) {
        self.documents.sort();
        self.operations.sort();
    }

    fn read(db: &Connection) -> Result<Self> {
        let mut domain = Self {
            documents: db
                .prepare("SELECT owner,scope,value FROM core_preferences_documents")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<_, _>>()?,
            operations: db
                .prepare(
                    "SELECT owner,operation,request_hash,result FROM core_preferences_operations",
                )?
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<_, _>>()?,
        };
        domain.sort();
        Ok(domain)
    }

    /// Store these rows unchanged, compare them, and take over the domain.
    ///
    /// # Errors
    /// When the ledger already has preferences or stored something else.
    pub fn import(&self, tx: &CoreTx<'_, PreferenceTables>, at_ms: i64) -> Result<()> {
        ensure!(
            Self::read(tx)? == Self::default(),
            "the ledger already has preferences"
        );
        for (owner, scope, value) in &self.documents {
            tx.execute(
                "INSERT INTO core_preferences_documents VALUES(?,?,?)",
                [owner, scope, value],
            )?;
        }
        for (owner, operation, hash, result) in &self.operations {
            tx.execute(
                "INSERT INTO core_preferences_operations VALUES(?,?,?,?)",
                [owner, operation, hash, result],
            )?;
        }
        ensure!(Self::read(tx)? == *self, "the imported preferences differ");
        tx.execute(
            "INSERT INTO core_preferences_moved VALUES(1,?,?,?,?)",
            params![
                self.documents.len(),
                self.operations.len(),
                crate::digest::hex_sha256(&serde_json::to_vec(self)?),
                at_ms
            ],
        )?;
        Ok(())
    }
}
