//! The images that only the home ledger names.
//!
//! The collector ([`crate::artifacts::ArtifactStore::prune_unreferenced`])
//! deletes what no transcript names. Once transcripts live in the ledger, it
//! has to ask there too, and to delete nothing when it gets no answer. The
//! Store notes that before the ledger gets its first transcript, so a
//! Controller whose ledger is closed or missing knows that it has to ask.

use std::collections::HashSet;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use parking_lot::RwLock;

use super::{SqliteStorage, StorageBackend, Store, observed_sql as sql};

/// A key of the Store itself, outside the Hub's settings, as in
/// `creation_receipts`.
const IN_USE: &str = "transcript_ledger:in_use";

type Read = Arc<dyn Fn() -> Result<HashSet<String>> + Send + Sync>;

/// How this process reads the ledger's images.
#[derive(Default)]
pub(super) struct LedgerImages(RwLock<Option<Read>>);

impl Store {
    /// Note durably that the ledger may hold transcripts. Call it before the
    /// first one is written there.
    pub async fn expect_ledger_images(&self) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("the ledger takes transcripts only from SQLite");
        };
        sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, 'true', ?2) \
             ON CONFLICT(key) DO NOTHING",
        )
        .bind(IN_USE)
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&db.pool)
        .await
        .context("note that the ledger holds transcripts")?;
        Ok(())
    }

    /// Say how to read the ledger's images: with
    /// [`crate::store::transcripts::images`]. `read` has to fail when the
    /// ledger is closed, and should not keep it open.
    pub fn read_ledger_images_with(
        &self,
        read: impl Fn() -> Result<HashSet<String>> + Send + Sync + 'static,
    ) {
        *self.ledger_images.0.write() = Some(Arc::new(read));
    }

    /// Every image that the ledger names or is about to name. Empty when it
    /// holds no transcripts. After an error nothing may be deleted.
    ///
    /// A row can be stored right after this read. Its image is safe all the
    /// same. It was prepared either before, and then its pin was still there
    /// and is part of the result, or after, and then it is new and the
    /// collector's grace period keeps it
    /// ([`crate::artifacts::ArtifactStore::prepare_images`]).
    pub(super) async fn ledger_images(&self, db: &SqliteStorage) -> Result<HashSet<String>> {
        let in_use: Option<(i64,)> = sql::query_as("SELECT 1 FROM settings WHERE key = ?1")
            .bind(IN_USE)
            .fetch_optional(&db.pool)
            .await
            .context("ask whether the ledger holds transcripts")?;
        if in_use.is_none() {
            // The main Store still names every image.
            return Ok(HashSet::new());
        }
        let read = self.ledger_images.0.read().clone();
        let read = read.context("the ledger with its images is not open")?;
        // The pins first: a commit gives its pins up only once it is durable.
        let mut images = crate::artifacts::pinned();
        let stored = tokio::task::spawn_blocking(move || read()).await?;
        images.extend(stored.context("images of the ledger")?);
        Ok(images)
    }
}
