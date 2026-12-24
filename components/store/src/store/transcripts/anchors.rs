//! The anchors of moved sessions, one session or all of them.

use std::sync::atomic::Ordering;

use anyhow::{Context as _, Result};
use sqlx::Row as _;

use super::{As, Row, content, decoded, has_transcripts, sql};
use crate::store::Store;

/// A row that an anchor key of a moved session names now.
#[derive(Debug, Clone)]
pub(in crate::store) struct MovedAnchor {
    pub session_id: String,
    pub key: String,
    /// Without its content unless it was asked for.
    pub row: Row,
}

impl Store {
    /// Whether the ledger keeps the session's transcript.
    pub(in crate::store) async fn is_in_ledger(&self, session_id: &str) -> Result<bool> {
        let moved = self.if_in_ledger(session_id, As::Session).await?;
        Ok(moved.is_some())
    }

    /// The row that `key` names in a moved session, and `None` for any other
    /// session.
    pub(in crate::store) async fn moved_anchor(
        &self,
        session_id: &str,
        key: &str,
    ) -> Result<Option<Option<Row>>> {
        match self.if_in_ledger(session_id, As::Session).await? {
            Some(mut rows) => rows.anchor(key).await.map(Some),
            None => Ok(None),
        }
    }

    /// One step through the rows that keys with this prefix name in a moved
    /// session, from sequence `from` on.
    pub(in crate::store) async fn moved_anchored(
        &self,
        session_id: &str,
        prefix: &str,
        from: u64,
        limit: usize,
    ) -> Result<Option<Vec<(String, Row)>>> {
        match self.if_in_ledger(session_id, As::Session).await? {
            Some(mut rows) => rows.anchored(prefix, from, limit).await.map(Some),
            None => Ok(None),
        }
    }

    /// The anchors of all moved sessions that begin with `prefix`, the newest
    /// first. Empty while nothing has moved.
    pub(in crate::store) async fn all_moved_anchors(
        &self,
        prefix: &str,
        limit: usize,
        with_content: bool,
    ) -> Result<Vec<MovedAnchor>> {
        let Some(home) = self.transcripts.0.get() else {
            return Ok(Vec::new());
        };
        if home.asked.load(Ordering::Acquire) && !home.in_use.load(Ordering::Acquire) {
            return Ok(Vec::new());
        }
        let mut ledger = sql::begin(&home.pool).await.context("open the ledger")?;
        if !has_transcripts(&mut ledger).await? {
            return Ok(Vec::new());
        }
        let stored = sql::query(
            "SELECT e.session_id, a.anchor_key, e.seq, e.created_at_ms, \
             CASE WHEN $3 THEN e.payload ELSE 'null' END, CASE WHEN $3 THEN e.object END \
             FROM (SELECT r.session_id, r.anchor_key, max(r.seq) AS seq \
                   FROM core_transcript_rows r JOIN core_transcript_sessions s USING(session_id) \
                   WHERE NOT s.importing AND s.deleted_at_ms IS NULL AND r.anchor_key IS NOT NULL \
                   AND r.seq >= s.cleared_before AND substr(r.anchor_key, 1, length($1)) = $1 \
                   GROUP BY r.session_id, r.anchor_key) a \
             JOIN core_transcript_rows e ON e.session_id = a.session_id AND e.seq = a.seq \
             ORDER BY e.created_at_ms DESC, e.session_id, e.seq DESC LIMIT $2",
        )
        .bind(prefix)
        .bind(i64::try_from(limit)?)
        .bind(with_content)
        .fetch_all(&mut *ledger)
        .await
        .context("read the anchors of moved sessions")?;
        let mut anchors = Vec::with_capacity(stored.len());
        for row in stored {
            let stored = (
                row.try_get(2)?,
                row.try_get(3)?,
                row.try_get(4)?,
                row.try_get(5)?,
            );
            anchors.push(MovedAnchor {
                session_id: row.try_get(0)?,
                key: row.try_get(1)?,
                row: decoded(content(Some(&home.objects), stored).await?)?,
            });
        }
        Ok(anchors)
    }
}
