//! The mark of switch B in the main Store, and the way back. While the mark is
//! there, triggers refuse every change of the old rows, whatever release runs.
//! Nothing sets it yet.
//!
//! The switch marks first and imports then, so a library in the ledger always
//! has the mark. The way back sets it to `returned` together with the rows, and
//! removes it once the ledger is empty. So a ledger with a library but without
//! a mark is an error, for example an older main Store after a restore, and
//! nothing here clears that ledger.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, bail, ensure};

use super::{StorageBackend, Store, import::Library, rows::LibraryTables, sql};
use crate::{
    actor_ledger::{Connection, CoreTx, Ledger, WriteClass},
    store::draft_documents::FolderTrashOnlyReceiptPayload,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fence {
    /// The ledger has the library, or an import runs.
    Moved,
    /// The main Store has it again; the ledger is not cleared yet.
    Returned,
}

/// What a way back could not use.
#[derive(Debug, PartialEq, Eq)]
pub struct Returned {
    /// Places of sessions that do not exist any more.
    pub without_session: usize,
}

macro_rules! main {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

/// Every row of the library, in place of those that are there.
macro_rules! put_back {
    ($tx:ident, $library:ident, $time:literal, $created:literal, $updated:literal,
     $deleted:literal) => {{
        for table in [
            "session_folders",
            "draft_documents",
            "draft_document_operations",
            "draft_document_history",
            "draft_document_trash_meta",
            "draft_document_tombstones",
            "draft_document_purged_ops",
            "draft_workspace_folder_imports",
            "folder_trash_only_receipts",
        ] {
            sql::query(&format!("DELETE FROM {table}"))
                .execute(&mut *$tx)
                .await?;
        }
        for row in &$library.folders.folders {
            sql::query(concat!(
                "INSERT INTO session_folders (id,owner_user_id,name,parent_id,project,position,\
                 defaults_json,trashed_at_ms,folder_revision,",
                $created,
                ",",
                $updated,
                ") VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,",
                $time
            ))
            .bind(&row.id)
            .bind(&row.owner_user_id)
            .bind(&row.name)
            .bind(&row.parent_id)
            .bind(&row.project)
            .bind(row.position)
            .bind(&row.defaults_json)
            .bind(row.trashed_at_ms)
            .bind(row.folder_revision)
            .bind(row.created_at_ms)
            .bind(row.updated_at_ms)
            .execute(&mut *$tx)
            .await?;
        }
        // Only what differs. The time of a session stays: no user changed it.
        let places: Vec<(String, String)> = sql::query_as(concat!(
            "SELECT id,folder_id FROM sessions WHERE folder_id IS NOT NULL AND ",
            $deleted,
            " IS NULL"
        ))
        .fetch_all(&mut *$tx)
        .await?;
        let before: BTreeSet<_> = places.into_iter().collect();
        let after: BTreeSet<_> = $library.folders.places.iter().cloned().collect();
        let cleared = before.difference(&after).map(|(id, _)| (id, None));
        let set = after
            .difference(&before)
            .map(|(id, folder)| (id, Some(folder)));
        for (session, folder) in cleared.chain(set) {
            sql::query("UPDATE sessions SET folder_id=$2 WHERE id=$1")
                .bind(session)
                .bind(folder)
                .execute(&mut *$tx)
                .await?;
        }

        let rows = $library.drafts.main_rows()?;
        // Today's writers lock these rows, and some look here for the owners.
        for owner in &rows.owners {
            sql::query(
                "INSERT INTO draft_document_owners (owner_user_id,revision) VALUES ($1,0)
                 ON CONFLICT (owner_user_id) DO NOTHING",
            )
            .bind(owner)
            .execute(&mut *$tx)
            .await?;
        }
        for (owner, id, value, metadata) in rows.documents {
            sql::query(
                "INSERT INTO draft_documents (owner_user_id,id,value,metadata)
                 VALUES ($1,$2,$3,$4)",
            )
            .bind(owner)
            .bind(id)
            .bind(value)
            .bind(metadata)
            .execute(&mut *$tx)
            .await?;
        }
        for (owner, id, revision, at, source, raw, origin, recovery) in rows.trash {
            sql::query(
                "INSERT INTO draft_document_trash_meta (owner_user_id,document_id,revision,
                   trashed_at_ms,source_session_id,raw_content_json,source_origin_json,
                   source_is_recovery)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
            )
            .bind(owner)
            .bind(id)
            .bind(revision)
            .bind(at)
            .bind(source)
            .bind(raw)
            .bind(origin)
            .bind(recovery)
            .execute(&mut *$tx)
            .await?;
        }
        for (owner, id, revision, value) in rows.history {
            sql::query(
                "INSERT INTO draft_document_history (owner_user_id,document_id,revision,value)
                 VALUES ($1,$2,$3,$4)",
            )
            .bind(owner)
            .bind(id)
            .bind(revision)
            .bind(value)
            .execute(&mut *$tx)
            .await?;
        }
        for (owner, operation, hash, id) in rows.operations {
            sql::query(
                "INSERT INTO draft_document_operations (owner_user_id,operation_id,request_hash,
                   document_id)
                 VALUES ($1,$2,$3,$4)",
            )
            .bind(owner)
            .bind(operation)
            .bind(hash)
            .bind(id)
            .execute(&mut *$tx)
            .await?;
        }
        for (owner, operation, hash, id, revision) in rows.purged {
            sql::query(
                "INSERT INTO draft_document_purged_ops (owner_user_id,operation_id,request_hash,
                   document_id,purged_revision)
                 VALUES ($1,$2,$3,$4,$5)",
            )
            .bind(owner)
            .bind(operation)
            .bind(hash)
            .bind(id)
            .bind(revision)
            .execute(&mut *$tx)
            .await?;
        }
        for row in rows.tombstones {
            sql::query(
                "INSERT INTO draft_document_tombstones (owner_user_id,document_id,revision,
                   purged_at_ms,restore_op_id,restored_row_id,restore_session_id,
                   restore_expected_revision,restore_expected_trashed_at_ms)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
            )
            .bind(row.0)
            .bind(row.1)
            .bind(row.2)
            .bind(row.3)
            .bind(row.4)
            .bind(row.5)
            .bind(row.6)
            .bind(row.7)
            .bind(row.8)
            .execute(&mut *$tx)
            .await?;
        }
        for (owner, id, folder) in rows.imports {
            sql::query(
                "INSERT INTO draft_workspace_folder_imports (owner_user_id,document_id,folder_id)
                 VALUES ($1,$2,$3)",
            )
            .bind(owner)
            .bind(id)
            .bind(folder)
            .execute(&mut *$tx)
            .await?;
        }
        for (id, payload, undone_at_ms) in &$library.receipts {
            let receipt: FolderTrashOnlyReceiptPayload = serde_json::from_str(payload)?;
            sql::query(
                "INSERT INTO folder_trash_only_receipts (receipt_id,owner_user_id,folder_id,
                   trashed_at_ms,payload_json,undone_at_ms)
                 VALUES ($1,$2,$3,$4,$5,$6)",
            )
            .bind(id)
            .bind(receipt.owner)
            .bind(receipt.folder_id)
            .bind(receipt.trashed_at_ms)
            .bind(payload)
            .bind(undone_at_ms)
            .execute(&mut *$tx)
            .await?;
        }
    }};
}

/// Nothing may still move between the ledger and the main Store.
pub(super) fn ensure_settled(db: &Connection) -> Result<()> {
    let open: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_library_transfers)
             OR EXISTS(SELECT 1 FROM core_library_operations WHERE phase='open')
             OR EXISTS(SELECT 1 FROM core_library_removals WHERE phase='open')
             OR EXISTS(SELECT 1 FROM core_library_agent_changes WHERE phase='open')",
        [],
        |row| row.get(0),
    )?;
    ensure!(!open, "a change of the library is still open");
    Ok(())
}

/// Forget the library. The operations that ended stay: their IDs are used up.
fn clear(tx: &CoreTx<'_, LibraryTables>, expected: &Library) -> Result<()> {
    ensure_settled(tx)?;
    ensure!(
        Library::read(tx)? == *expected,
        "the library in the ledger changed meanwhile"
    );
    for table in [
        "folders",
        "places",
        "folders_moved",
        "documents",
        "document_history",
        "document_receipts",
        "document_tombstones",
        "folder_imports",
        "receipts",
        "drafts_moved",
        "trashed",
    ] {
        tx.execute(&format!("DELETE FROM core_library_{table}"), [])?;
    }
    Ok(())
}

impl Store {
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn library_fence(&self) -> Result<Option<Fence>> {
        let state: Option<String> = main!(
            self,
            db,
            sql::query_scalar("SELECT state FROM library_moved")
                .fetch_optional(&db.pool)
                .await?
        );
        Ok(match state.as_deref() {
            None => None,
            Some("moved") => Some(Fence::Moved),
            Some("returned") => Some(Fence::Returned),
            Some(other) => bail!("unknown state {other} of the library mark"),
        })
    }

    /// Refuse every change of the library in the main Store from now on. A
    /// change that runs already ends first. Twice is harmless.
    ///
    /// # Errors
    /// When a way back has not ended, or when a running change does not end.
    pub async fn fence_library(&self) -> Result<()> {
        const MARK: &str = "INSERT INTO library_moved (singleton,state) VALUES (1,'moved')";
        match self.library_fence().await? {
            None => {}
            Some(Fence::Moved) => return Ok(()),
            Some(Fence::Returned) => bail!("the way back of the library has not ended"),
        }
        // Folders that a replaced Agent still owes are written now, and none is
        // owed again: with the mark a replacement gets its list from the library.
        let _turn = self.change_catalog().await?;
        // A read repairs drafts of an earlier release. Later it could not.
        self.main_drafts().await?;
        match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                // A change that has passed its trigger commits before this.
                sql::query("SET LOCAL lock_timeout='10s'")
                    .execute(&mut *tx)
                    .await?;
                sql::query(
                    "LOCK TABLE sessions,session_folders,draft_document_owners,draft_documents,
                       draft_document_operations,draft_document_history,draft_document_trash_meta,
                       draft_document_tombstones,draft_document_purged_ops,
                       draft_workspace_folder_imports,folder_trash_only_receipts
                     IN SHARE MODE",
                )
                .execute(&mut *tx)
                .await
                .context("a change of the library does not end")?;
                sql::query(MARK).execute(&mut *tx).await?;
                sql::commit(tx).await?;
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::immediate(&db.pool, "library::fence").await?;
                sql::query(MARK).execute(&mut *tx).await?;
                sql::commit(tx).await?;
            }
        }
        Ok(())
    }

    /// Allow changes again after an import that did not happen.
    ///
    /// # Errors
    /// When the ledger has a library: then only [`Self::return_library`] helps.
    pub async fn unfence_library(&self, ledger: &Ledger) -> Result<()> {
        let library = read(ledger).await?;
        ensure!(
            library == Library::default(),
            "the library is in the Home ledger"
        );
        self.remove_fence().await
    }

    pub(super) async fn remove_fence(&self) -> Result<()> {
        main!(self, db, {
            sql::query("DELETE FROM library_moved")
                .execute(&db.pool)
                .await?;
        });
        Ok(())
    }

    /// The way back: the main Store gets every row of the ledger and allows
    /// changes again, in one transaction. Then both are compared, and the
    /// ledger is cleared. The caller stops every writer of the library first.
    ///
    /// It can end anywhere and be called again. Until the ledger is cleared, a
    /// difference makes the ledger count again.
    ///
    /// # Errors
    /// When the library did not move, when a change of it is still open, or
    /// when a row cannot be written.
    pub async fn return_library(&self, ledger: &Ledger) -> Result<Returned> {
        let mark = self.library_fence().await?;
        let mark = mark.context("the library has not moved")?;
        let library = read(ledger).await?;
        let mut kept = library.clone();
        if mark == Fence::Returned && library == Library::default() {
            self.remove_fence().await?;
            return Ok(Returned { without_session: 0 });
        }
        let live = self.live_sessions().await?;
        kept.folders.places.retain(|(id, _)| live.contains(id));
        let without_session = library.folders.places.len() - kept.folders.places.len();

        if mark == Fence::Moved {
            self.put_library_back(&kept).await?;
        }
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the library is back")?;
        if self.main_library().await? != kept {
            main!(self, db, {
                sql::query("UPDATE library_moved SET state='moved'")
                    .execute(&db.pool)
                    .await?;
            });
            bail!("the library in the main Store differs; the ledger keeps it");
        }
        ledger
            .core::<LibraryTables, _>(WriteClass::Control, move |tx| clear(tx, &library))
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the ledger is cleared")?;
        self.remove_fence().await?;
        Ok(Returned { without_session })
    }

    async fn put_library_back(&self, library: &Library) -> Result<()> {
        const MARK: &str = "UPDATE library_moved SET state='returned' WHERE state='moved'";
        match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                let marked = sql::query(MARK).execute(&mut *tx).await?;
                ensure!(marked.rows_affected() == 1, "the library mark has gone");
                put_back!(
                    tx,
                    library,
                    "to_timestamp($10::bigint::double precision/1000),\
                     to_timestamp($11::bigint::double precision/1000))",
                    "created_at",
                    "updated_at",
                    "deleted_at"
                );
                #[cfg(any(test, feature = "test-support"))]
                super::faults::hit("inside the way back")?;
                sql::commit(tx).await?;
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::immediate(&db.pool, "library::put_back").await?;
                let marked = sql::query(MARK).execute(&mut *tx).await?;
                ensure!(marked.rows_affected() == 1, "the library mark has gone");
                put_back!(
                    tx,
                    library,
                    "$10,$11)",
                    "created_at_ms",
                    "updated_at_ms",
                    "deleted_at_ms"
                );
                #[cfg(any(test, feature = "test-support"))]
                super::faults::hit("inside the way back")?;
                sql::commit(tx).await?;
            }
        }
        Ok(())
    }

    async fn live_sessions(&self) -> Result<BTreeSet<String>> {
        let rows: Vec<String> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar("SELECT id FROM sessions WHERE deleted_at IS NULL")
                    .fetch_all(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar("SELECT id FROM sessions WHERE deleted_at_ms IS NULL")
                    .fetch_all(&db.pool)
                    .await?
            }
        };
        Ok(rows.into_iter().collect())
    }
}

async fn read(ledger: &Ledger) -> Result<Library> {
    let ledger = ledger.clone();
    tokio::task::spawn_blocking(move || {
        ledger.install_core::<LibraryTables>()?;
        ledger.read(|db| {
            ensure_settled(db)?;
            Library::read(db)
        })
    })
    .await?
}
