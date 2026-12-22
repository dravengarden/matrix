//! What the import into the transcript record reads from the old rows
//! ([`crate::transcript::import`]). Nothing here writes.

use std::collections::HashMap;

use anyhow::{Context as _, Result, bail};
use futures::TryStreamExt as _;

use super::{SqliteStorage, StorageBackend, Store, sql};

/// Everything about a session's transcript beside its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptHead {
    pub next_seq: u64,
    /// Rows below this never change, because a fork reads them.
    pub freeze_floor: u64,
    /// Each fork with the first sequence it does not read.
    pub forks: Vec<(String, u64)>,
    /// Which row each anchor names now.
    pub anchors: HashMap<String, u64>,
    /// Every Provider that the session uses or used, once each.
    pub providers: Vec<String>,
    /// A fork of the session is being made, and reads rows that no lineage
    /// record names yet.
    pub forking: bool,
}

/// One stored row, with its JSON as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldRow {
    pub seq: u64,
    pub at_ms: i64,
    pub payload: String,
}

fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).context("negative stored sequence")
}

impl Store {
    fn transcript_source(&self) -> Result<&SqliteStorage> {
        match &self.backend {
            StorageBackend::Sqlite(db) => Ok(db),
            StorageBackend::Postgres(_) => bail!("the ledger takes transcripts only from SQLite"),
        }
    }

    /// `None` when there is no such session.
    pub async fn transcript_head(&self, session_id: &str) -> Result<Option<TranscriptHead>> {
        let db = self.transcript_source()?;
        // One snapshot for all of it.
        let mut tx = db.pool.begin().await.context("read transcript head")?;
        let next: Option<(i64,)> = sql::query_as("SELECT next_seq FROM sessions WHERE id = ?1")
            .bind(session_id)
            .fetch_optional(&mut *tx)
            .await
            .context("SELECT SQLite transcript sequence")?;
        let Some((next_seq,)) = next else {
            return Ok(None);
        };
        // A sealed or detached edge reads archived rows, not these.
        let edges: Vec<(String, i64)> = sql::query_as(
            "SELECT child_session_id, max(before_seq) FROM session_lineage_edges \
             WHERE parent_session_id = ?1 AND segment_id IS NULL AND NOT display_detached \
             AND before_seq > 0 GROUP BY child_session_id ORDER BY child_session_id",
        )
        .bind(session_id)
        .fetch_all(&mut *tx)
        .await
        .context("SELECT SQLite transcript forks")?;
        let (forking,): (i64,) = sql::query_as(
            "SELECT EXISTS(SELECT 1 FROM session_duplicate_receipts \
             WHERE source_session_id = ?1 AND state = 'reserved')",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await
        .context("SELECT SQLite forks in progress")?;
        let providers: Vec<String> = sql::query_scalar(
            "SELECT provider FROM sessions WHERE id = ?1 \
             UNION SELECT provider FROM session_agents WHERE session_id = ?1 ORDER BY 1",
        )
        .bind(session_id)
        .fetch_all(&mut *tx)
        .await
        .context("SELECT SQLite transcript providers")?;
        let anchors: Vec<(String, i64)> =
            sql::query_as("SELECT anchor_key, seq FROM transcript_anchors WHERE session_id = ?1")
                .bind(session_id)
                .fetch_all(&mut *tx)
                .await
                .context("SELECT SQLite transcript anchors")?;
        let forks = edges
            .into_iter()
            .map(|(fork, before)| Ok((fork, unsigned(before)?)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(TranscriptHead {
            next_seq: unsigned(next_seq)?,
            freeze_floor: forks.iter().map(|(_, before)| *before).max().unwrap_or(0),
            forks,
            anchors: anchors
                .into_iter()
                .map(|(key, seq)| Ok((key, unsigned(seq)?)))
                .collect::<Result<_>>()?,
            providers,
            forking: forking != 0,
        }))
    }

    /// The rows from `from` on, up to about `bytes` of JSON and at least one.
    /// Empty when there are none left.
    pub async fn transcript_rows(
        &self,
        session_id: &str,
        from: u64,
        bytes: usize,
    ) -> Result<Vec<OldRow>> {
        let db = self.transcript_source()?;
        let mut rows = sql::query_as::<_, (i64, i64, String)>(
            "SELECT seq, ts_ms, payload FROM events WHERE session_id = ?1 AND seq >= ?2 \
             ORDER BY seq",
        )
        .bind(session_id)
        .bind(i64::try_from(from)?)
        .fetch(&db.pool);
        let (mut batch, mut size) = (Vec::new(), 0);
        while size < bytes
            && let Some((seq, at_ms, payload)) = rows
                .try_next()
                .await
                .context("SELECT SQLite transcript rows")?
        {
            size += payload.len();
            batch.push(OldRow {
                seq: unsigned(seq)?,
                at_ms,
                payload,
            });
        }
        Ok(batch)
    }
}
