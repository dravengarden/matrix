//! What the import into the transcript record reads from the old rows
//! ([`crate::transcript::import`]). Nothing here writes.

use std::collections::HashMap;

use anyhow::{Context as _, Result, bail};
use futures::TryStreamExt as _;

use super::{SqliteStorage, StorageBackend, Store, sql};

/// The Providers whose sessions this release may move. A session counts with
/// every Provider that it ever used. A later release adds the next one.
/// Everything on Anthropic accounts, and everything that runs the same agent,
/// comes last and only on the owner's word: `claude-code`,
/// `matrix-pi-anthropic`, `claude-deepseek`.
pub const MOVABLE: &[&str] = &["codex", "antigravity"];

/// Providers with an Anthropic account. Their sessions stay whatever else may
/// move, until a release takes them out of this list.
pub const ANTHROPIC: &[&str] = &["claude-code", "claude-deepseek", "matrix-pi-anthropic"];

/// The first of these Providers that keeps a session in the main Store, when
/// only those in `movable` may leave it.
#[must_use]
pub fn staying<'a>(providers: &'a [String], movable: &[&str]) -> Option<&'a str> {
    let mut providers = providers.iter().map(String::as_str);
    providers.find(|provider| ANTHROPIC.contains(provider) || !movable.contains(provider))
}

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
    /// The session is changing its agent, which writes a row past the Hub.
    pub advancing: bool,
}

/// One stored row, with its JSON as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldRow {
    pub seq: u64,
    pub at_ms: i64,
    pub payload: String,
}

/// What speaks for or against a move of one session, as far as the main Store
/// knows. The Hub adds whether the session is idle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub session_id: String,
    pub providers: Vec<String>,
    pub rows: u64,
    pub bytes: u64,
    pub moved: bool,
    /// Why it cannot move now. Empty for a session that can.
    pub reasons: Vec<&'static str>,
}

/// The session, its providers, rows and bytes, and whether it moved, is
/// cleared, copied, or changes its agent.
type Facts = (String, String, i64, i64, bool, bool, bool, bool);

fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).context("negative stored sequence")
}

impl Store {
    /// Every Provider that the session uses or used, for the refusal before
    /// anything of a move begins. Empty when there is no such session.
    ///
    /// # Errors
    /// Outside SQLite, or when the Store cannot be read.
    pub async fn transcript_providers(&self, session_id: &str) -> Result<Vec<String>> {
        let head = self.transcript_head(session_id).await?;
        Ok(head.map_or_default(|head| head.providers))
    }

    pub(super) fn transcript_source(&self) -> Result<&SqliteStorage> {
        match &self.backend {
            StorageBackend::Sqlite(db) => Ok(db),
            StorageBackend::Postgres(_) => bail!("the ledger takes transcripts only from SQLite"),
        }
    }

    /// Every session, with what a move of it would have to copy. Reads only.
    ///
    /// # Errors
    /// Outside SQLite, or when the Store cannot be read.
    pub async fn transcript_candidates(&self) -> Result<Vec<Candidate>> {
        let db = self.transcript_source()?;
        let facts: Vec<Facts> = sql::query_as(
            "SELECT s.id, \
             (SELECT group_concat(provider, ',') FROM (SELECT s.provider AS provider UNION \
                SELECT a.provider FROM session_agents a WHERE a.session_id = s.id ORDER BY 1)), \
             (SELECT count(*) FROM events e WHERE e.session_id = s.id), \
             (SELECT coalesce(sum(octet_length(e.payload)), 0) FROM events e \
                WHERE e.session_id = s.id), \
             EXISTS(SELECT 1 FROM settings WHERE key = 'transcript_ledger:session:' || s.id), \
             EXISTS(SELECT 1 FROM settings WHERE key = 'transcript_ledger:clear:' || s.id), \
             EXISTS(SELECT 1 FROM session_duplicate_receipts d \
                WHERE d.source_session_id = s.id AND d.state = 'reserved'), \
             EXISTS(SELECT 1 FROM session_agent_advances v \
                WHERE v.session_id = s.id AND v.phase NOT IN ('committed', 'aborted')) \
             FROM sessions s ORDER BY s.id",
        )
        .fetch_all(&db.pool)
        .await
        .context("SELECT SQLite transcript candidates")?;
        let candidate =
            |(session_id, providers, rows, bytes, moved, clearing, forking, advancing): Facts| {
                let providers: Vec<_> = providers.split(',').map(str::to_owned).collect();
                let reasons = [
                    (moved, "moved"),
                    (staying(&providers, MOVABLE).is_some(), "provider"),
                    (clearing, "clear_pending"),
                    (forking, "fork_pending"),
                    (advancing, "advance_pending"),
                ];
                Ok(Candidate {
                    session_id,
                    rows: unsigned(rows)?,
                    bytes: unsigned(bytes)?,
                    moved,
                    reasons: reasons
                        .into_iter()
                        .filter_map(|(is, reason)| is.then_some(reason))
                        .collect(),
                    providers,
                })
            };
        facts.into_iter().map(candidate).collect()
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
        let advancing: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM session_agent_advances \
             WHERE session_id = ?1 AND phase NOT IN ('committed', 'aborted'))",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await
        .context("SELECT SQLite agent advances")?;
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
            advancing,
        }))
    }

    /// These rows, as far as they are there.
    pub async fn transcript_rows_at(&self, session_id: &str, at: &[u64]) -> Result<Vec<OldRow>> {
        let db = self.transcript_source()?;
        let rows: Vec<(i64, i64, String)> = sql::query_as(
            "SELECT seq, ts_ms, payload FROM events WHERE session_id = ?1 \
             AND seq IN (SELECT value FROM json_each(?2)) ORDER BY seq",
        )
        .bind(session_id)
        .bind(serde_json::to_string(at)?)
        .fetch_all(&db.pool)
        .await
        .context("SELECT SQLite transcript rows again")?;
        rows.into_iter()
            .map(|(seq, at_ms, payload)| {
                Ok(OldRow {
                    seq: unsigned(seq)?,
                    at_ms,
                    payload,
                })
            })
            .collect()
    }

    /// How many old rows these sessions have together, counted in an index.
    pub(super) async fn transcript_rows_of(&self, sessions: &[String]) -> Result<i64> {
        let db = self.transcript_source()?;
        sql::query_scalar(
            "SELECT count(*) FROM events WHERE session_id IN (SELECT value FROM json_each(?1))",
        )
        .bind(serde_json::to_string(sessions)?)
        .fetch_one(&db.pool)
        .await
        .context("count the old rows of moved transcripts")
    }

    pub async fn transcript_row_count(&self, session_id: &str) -> Result<u64> {
        let db = self.transcript_source()?;
        let rows: i64 = sql::query_scalar("SELECT count(*) FROM events WHERE session_id = ?1")
            .bind(session_id)
            .fetch_one(&db.pool)
            .await
            .context("count SQLite transcript rows")?;
        unsigned(rows)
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
