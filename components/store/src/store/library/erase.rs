//! Old copies of drafts that were deleted for ever after the library had moved.
//! The ledger erases such a draft, but the main Store still has its rows from
//! before the move, and the fence keeps them there.
//!
//! Only a person erases them, in one transaction of the main Store: the fence
//! opens, these rows go and the fence closes. Nobody else ever sees it open, and
//! a process that ends in between has erased nothing. This cannot be undone.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, bail, ensure};
use serde::Serialize;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{StorageBackend, Store, side::Side, sql};
use crate::actor_ledger::Connection;

/// How much there is. Never what.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct OldCopies {
    /// Drafts deleted for ever that still have old rows.
    pub drafts: usize,
    pub documents: u64,
    pub versions: u64,
    pub trash_rows: u64,
    /// Drafts that went back into their session. They were not deleted, so
    /// their old rows always stay.
    pub restored: usize,
}

/// An owner and a draft.
type Key = (String, String);

struct Gone {
    deleted: BTreeSet<Key>,
    restored: BTreeSet<Key>,
}

/// What the ledger has recorded as gone. A draft that is there again is not.
fn gone(db: &Connection) -> Result<Gone> {
    let mut gone = Gone {
        deleted: BTreeSet::new(),
        restored: BTreeSet::new(),
    };
    let mut rows = db.prepare(
        "SELECT owner,document,restore_operation IS NOT NULL
         FROM core_library_document_tombstones AS gone
         WHERE NOT EXISTS (SELECT 1 FROM core_library_documents AS draft
             WHERE draft.owner=gone.owner AND draft.id=gone.document)",
    )?;
    let rows = rows.query_map([], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))?;
    for row in rows {
        let (key, restored) = row?;
        let set = if restored {
            &mut gone.restored
        } else {
            &mut gone.deleted
        };
        set.insert(key);
    }
    Ok(gone)
}

/// The old rows of one draft: the draft, its versions and its Trash row.
macro_rules! old_rows {
    ($tx:ident, $key:expr) => {{
        let (owner, id) = $key;
        let rows: (i64, i64, i64) = sql::query_as(
            "SELECT
               (SELECT count(*) FROM draft_documents WHERE owner_user_id=$1 AND id=$2),
               (SELECT count(*) FROM draft_document_history
                WHERE owner_user_id=$1 AND document_id=$2),
               (SELECT count(*) FROM draft_document_trash_meta
                WHERE owner_user_id=$1 AND document_id=$2)",
        )
        .bind(owner)
        .bind(id)
        .fetch_one(&mut *$tx)
        .await?;
        [
            u64::try_from(rows.0)?,
            u64::try_from(rows.1)?,
            u64::try_from(rows.2)?,
        ]
    }};
}

macro_rules! count {
    ($tx:ident, $gone:ident) => {{
        let mut found = OldCopies::default();
        for key in &$gone.deleted {
            let rows = old_rows!($tx, key);
            found.drafts += usize::from(rows != [0; 3]);
            found.documents += rows[0];
            found.versions += rows[1];
            found.trash_rows += rows[2];
        }
        for key in &$gone.restored {
            found.restored += usize::from(old_rows!($tx, key) != [0; 3]);
        }
        found
    }};
}

/// Set the state of the mark, which the fence obeys.
macro_rules! fence {
    ($tx:ident, $from:literal, $to:literal) => {
        let changed = sql::query(concat!(
            "UPDATE library_moved SET state='",
            $to,
            "' WHERE state='",
            $from,
            "'"
        ))
        .execute(&mut *$tx)
        .await?
        .rows_affected();
        ensure!(changed == 1, "the library mark has changed");
    };
}

macro_rules! erase {
    ($tx:ident, $gone:ident, $drafts:ident) => {{
        let found = count!($tx, $gone);
        ensure!(
            found.drafts == $drafts,
            "there are old copies of {} drafts, not of {}; nothing was erased",
            found.drafts,
            $drafts
        );
        if found.drafts == 0 {
            return Ok(found);
        }
        fence!($tx, "moved", "returned");
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the fence opened")?;
        let mut erased = [0; 3];
        for (owner, id) in &$gone.deleted {
            for (erased, delete) in erased.iter_mut().zip([
                "DELETE FROM draft_documents WHERE owner_user_id=$1 AND id=$2",
                "DELETE FROM draft_document_history WHERE owner_user_id=$1 AND document_id=$2",
                "DELETE FROM draft_document_trash_meta WHERE owner_user_id=$1 AND document_id=$2",
            ]) {
                let rows = sql::query(delete)
                    .bind(owner)
                    .bind(id)
                    .execute(&mut *$tx)
                    .await?;
                *erased += rows.rows_affected();
            }
        }
        ensure!(
            erased == [found.documents, found.versions, found.trash_rows],
            "other rows would go than were counted"
        );
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the old copies are deleted")?;
        fence!($tx, "returned", "moved");
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the fence closed")?;
        found
    }};
}

impl Store {
    /// How many old copies there are. It changes nothing.
    ///
    /// # Errors
    /// When the library is not in the ledger, or a side cannot be read.
    pub async fn old_copies_of_deleted_drafts(&self) -> Result<OldCopies> {
        // No move while this runs.
        let side = self.library.side.read().await;
        let gone = self.gone_drafts(&side).await?;
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                count!(tx, gone)
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                count!(tx, gone)
            }
        })
    }

    /// Erase them, all or none. `drafts` is how many a person has seen there.
    ///
    /// # Errors
    /// When there are more or fewer, when the library is not in the ledger, or
    /// when a side cannot be read or written. Then nothing was erased.
    pub async fn erase_old_copies_of_deleted_drafts(&self, drafts: usize) -> Result<OldCopies> {
        let side = self.library.side.read().await;
        let gone = self.gone_drafts(&side).await?;
        let erased = match &self.backend {
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                let erased = erase!(tx, gone, drafts);
                sql::commit(tx).await?;
                erased
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::immediate(&db.pool, "library::erase").await?;
                // Without it the text stays in the file until its pages are used
                // again. The setting is that of the connection.
                let before: i64 = sql::query_scalar("PRAGMA secure_delete")
                    .fetch_one(&mut *tx)
                    .await?;
                let on: i64 = sql::query_scalar("PRAGMA secure_delete=ON")
                    .fetch_one(&mut *tx)
                    .await?;
                ensure!(on == 1, "the file would keep the text");
                let erased = erase!(tx, gone, drafts);
                let _: i64 = sql::query_scalar(&format!("PRAGMA secure_delete={before}"))
                    .fetch_one(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                erased
            }
        };
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the erasing")?;
        tracing::info!(?erased, "old copies of deleted drafts were erased");
        Ok(erased)
    }

    async fn gone_drafts(&self, side: &Side) -> Result<Gone> {
        let home = side.clone().home()?;
        let home = home.context("the library is in the main Store; there are no old copies")?;
        if self.library_fence().await? != Some(super::fence::Fence::Moved) {
            bail!("the library mark does not say that it has moved");
        }
        home.read(gone).await
    }
}
