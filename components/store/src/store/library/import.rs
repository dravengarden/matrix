//! Everything of switch B at once: folders, places, drafts and the receipts of
//! folders that went into the Trash alone. One commit, together with the mark
//! that keeps out releases which would not read it. No release does this yet.
use std::path::Path;

use anyhow::{Result, ensure};
use rusqlite::params;

use super::{
    StorageBackend, Store,
    documents::Drafts,
    folders::{self, Contents},
    marks,
    rows::LibraryTables,
    sql,
};
use crate::{
    actor_ledger::{Connection, CoreTx, Ledger, WriteClass},
    ledger_format,
};

/// A receipt with its stored text, and when it was undone.
type Receipt = (String, String, Option<i64>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub folders: Contents,
    pub drafts: Drafts,
    pub(super) receipts: Vec<Receipt>,
}

impl Library {
    /// # Errors
    /// When the ledger cannot be read.
    pub fn read(db: &Connection) -> Result<Self> {
        Ok(Self {
            folders: folders::read(db)?,
            drafts: Drafts::read(db)?,
            receipts: db
                .prepare("SELECT id,payload,undone_at_ms FROM core_library_receipts ORDER BY id")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<_, _>>()?,
        })
    }

    /// Of the drafts and receipts. The folders have their own.
    fn digest(&self) -> Result<String> {
        let parts = (self.drafts.digest()?, &self.receipts);
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&parts)?))
    }

    /// Store these rows and compare them. Returns the folders without their
    /// parent, which are now at the top level; nothing else changes.
    fn import(self, tx: &CoreTx<'_, LibraryTables>, at_ms: i64) -> Result<Vec<String>> {
        ensure!(
            Self::read(tx)? == Self::default(),
            "the ledger already has a library"
        );
        self.drafts.import(tx)?;
        for (id, payload, undone_at_ms) in &self.receipts {
            tx.execute(
                "INSERT INTO core_library_receipts VALUES(?,?,?)",
                params![id, payload, undone_at_ms],
            )?;
        }
        let stored = Self::read(tx)?;
        ensure!(
            stored.receipts == self.receipts,
            "the imported folder receipts differ"
        );
        let [documents, versions, operations, tombstones] = self.drafts.counts();
        tx.execute(
            "INSERT INTO core_library_drafts_moved VALUES(1,?,?,?,?,?,?,?)",
            params![
                documents,
                versions,
                operations,
                tombstones,
                self.receipts.len(),
                self.digest()?,
                at_ms
            ],
        )?;
        self.folders.import(tx, at_ms)
    }
}

impl Store {
    /// Everything that switch B moves, as the main Store has it. This repairs
    /// drafts first, like today's reads.
    ///
    /// # Errors
    /// When a row cannot be read.
    pub async fn main_library(&self) -> Result<Library> {
        macro_rules! receipts {
            ($db:expr) => {
                sql::query_as(
                    "SELECT receipt_id,payload_json,undone_at_ms FROM folder_trash_only_receipts",
                )
                .fetch_all(&$db.pool)
                .await?
            };
        }
        let mut receipts: Vec<Receipt> = match &self.backend {
            StorageBackend::Postgres(db) => receipts!(db),
            StorageBackend::Sqlite(db) => receipts!(db),
        };
        receipts.sort();
        Ok(Library {
            folders: self.main_folders().await?,
            drafts: self.main_drafts().await?,
            receipts,
        })
    }

    /// Copy the library into the ledger. This only copies: the switch has to
    /// stop every writer of the main Store first, and to leave a mark there.
    /// Returns the folders that had no parent.
    ///
    /// # Errors
    /// While this release or this host does not allow the format. When a session
    /// is reserved, when the ledger has a library, or when the copy differs.
    /// Then nothing was stored.
    pub async fn import_library(&self, ledger: &Ledger, floor: &Path) -> Result<Vec<String>> {
        self.import_library_as(ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The import of a later release, which writes the format.
    ///
    /// # Errors
    /// Like the import.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn import_library_for_test(
        &self,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<Vec<String>> {
        self.import_library_as(ledger, floor, &[ledger_format::LIBRARY])
            .await
    }

    pub(super) async fn import_library_as(
        &self,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<Vec<String>> {
        const FORMAT: u32 = ledger_format::LIBRARY;
        ensure!(
            writes.contains(&FORMAT) && ledger_format::reader_floor(floor) >= FORMAT,
            "rollback_release_unverified"
        );
        ensure!(
            self.reserved_sessions().await?.is_empty()
                && self.open_draft_transfers().await?.is_empty(),
            "a move of sessions or drafts is still open"
        );
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<LibraryTables>()).await??;
        let library = self.main_library().await?;
        let trashed = self.trashed_sessions().await?;
        let trashed = trashed.into_iter().map(|(id, mark)| (id, Some(mark)));
        let trashed = trashed.collect();
        let (floor, now) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<LibraryTables, _>(WriteClass::Control, move |tx| {
                let orphans = library.import(tx, now)?;
                marks::write(tx, &trashed)?;
                ledger_format::mark_as(tx, &floor, FORMAT, writes)?;
                #[cfg(any(test, feature = "test-support"))]
                super::faults::hit("inside the library commit")?;
                Ok(orphans)
            })
            .await
    }
}
