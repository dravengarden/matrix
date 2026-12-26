//! What the main Store does when it gets a transcript back from the ledger.
//!
//! While the session has its mark nobody reads its old rows, so they can be
//! made new in steps. The ledger decides, as it did for the move: until it has
//! given the transcript up, [`RETURNING`] means that it still keeps it.

use anyhow::{Context as _, Result, ensure};

use super::{MOVED, Store, mark_key, sql};
use crate::store::transcript_source::{OldRow, TranscriptHead};

/// The ledger may have given the transcript up. It tells.
pub(super) const RETURNING: &str = "\"returning\"";
/// How often the last step is tried, 100 ms apart.
const TRIES: usize = 5;

/// A session that came back, a private key beside its mark. A ledger that still
/// keeps such a session is an old one, restored from a backup.
pub(super) fn returned_key(session_id: &str) -> String {
    format!("transcript_ledger:returned:{session_id}")
}

/// What the main Store knows about a session that may come back.
pub(crate) struct MainTranscriptState {
    pub head: TranscriptHead,
    /// The ledger has not finished a Clear.
    pub clearing: bool,
}

impl Store {
    pub(crate) async fn main_transcript_state(&self, id: &str) -> Result<MainTranscriptState> {
        let head = self.transcript_head(id).await?;
        Ok(MainTranscriptState {
            head: head.context("no such session")?,
            clearing: self.pending_clear(id).await?.is_some(),
        })
    }

    /// Make the old rows in `from..to` the same as these, and read them back.
    /// Returns how many were different.
    ///
    /// # Errors
    /// Unless the ledger keeps the transcript.
    pub(crate) async fn renew_old_rows(
        &self,
        session_id: &str,
        from: u64,
        to: Option<u64>,
        rows: &[OldRow],
    ) -> Result<u64> {
        let old = self.old_rows(session_id, from, to).await?;
        let stays = |row: &&OldRow| {
            let at = old.binary_search_by_key(&row.seq, |old| old.seq);
            at.is_ok_and(|at| old[at] == **row)
        };
        let changed: Vec<_> = rows.iter().filter(|row| !stays(row)).collect();
        let gone = |old: &&OldRow| rows.binary_search_by_key(&old.seq, |row| row.seq).is_err();
        let gone: Vec<u64> = old.iter().filter(gone).map(|old| old.seq).collect();
        if changed.is_empty() && gone.is_empty() {
            return Ok(0);
        }
        let db = self.sqlite();
        let mut tx = sql::immediate(&db.pool, "events::renew_old_rows").await?;
        let hidden: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1 AND value = $2)",
        )
        .bind(mark_key(session_id))
        .bind(MOVED)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(hidden, "the main Store has the transcript of {session_id}");
        for seq in &gone {
            sql::query("DELETE FROM events WHERE session_id = $1 AND seq = $2")
                .bind(session_id)
                .bind(i64::try_from(*seq)?)
                .execute(&mut *tx)
                .await
                .context("delete an old row")?;
        }
        for row in &changed {
            sql::query(
                "INSERT INTO events(session_id, seq, ts_ms, payload) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT(session_id, seq) DO UPDATE SET ts_ms = excluded.ts_ms, \
                 payload = excluded.payload",
            )
            .bind(session_id)
            .bind(i64::try_from(row.seq)?)
            .bind(row.at_ms)
            .bind(&row.payload)
            .execute(&mut *tx)
            .await
            .context("renew an old row")?;
        }
        sql::commit(tx).await.context("renew old rows")?;
        ensure!(
            self.old_rows(session_id, from, to).await? == rows,
            "the old rows from {from} on differ from the ledger"
        );
        Ok(u64::try_from(changed.len() + gone.len())?)
    }

    async fn old_rows(&self, session_id: &str, from: u64, to: Option<u64>) -> Result<Vec<OldRow>> {
        let db = self.sqlite();
        let rows: Vec<(i64, i64, String)> = sql::query_as(
            "SELECT seq, ts_ms, payload FROM events \
             WHERE session_id = $1 AND seq >= $2 AND seq < $3 ORDER BY seq",
        )
        .bind(session_id)
        .bind(i64::try_from(from)?)
        .bind(to.map_or(Ok(i64::MAX), i64::try_from)?)
        .fetch_all(&db.pool)
        .await
        .context("read old rows")?;
        let row = |(seq, at_ms, payload)| {
            Ok(OldRow {
                seq: u64::try_from(seq)?,
                at_ms,
                payload,
            })
        };
        rows.into_iter().map(row).collect()
    }

    /// The last step before the ledger gives the session up: the anchors that
    /// changed, and the mark.
    pub(crate) async fn begin_return(
        &self,
        session_id: &str,
        anchors: &[(String, u64)],
    ) -> Result<()> {
        let db = self.sqlite();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut tx = sql::immediate(&db.pool, "settings::begin_return").await?;
        for (key, seq) in anchors {
            sql::query(
                "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms, \
                 agent_no) VALUES ($1, $2, $3, $4, COALESCE((SELECT agent_no FROM session_agents \
                 WHERE session_id = $1 AND state = 'active'), 1)) \
                 ON CONFLICT(session_id, anchor_key) DO UPDATE SET seq = excluded.seq, \
                 created_at_ms = excluded.created_at_ms",
            )
            .bind(session_id)
            .bind(key)
            .bind(i64::try_from(*seq)?)
            .bind(now_ms)
            .execute(&mut *tx)
            .await
            .context("return an anchor")?;
        }
        let marked = sql::query(
            "UPDATE settings SET value = $1, updated_at_ms = $2 WHERE key = $3 AND value = $4",
        )
        .bind(RETURNING)
        .bind(now_ms)
        .bind(mark_key(session_id))
        .bind(MOVED)
        .execute(&mut *tx)
        .await
        .context("mark a transcript that comes back")?;
        ensure!(marked.rows_affected() == 1, "{session_id} has not moved");
        sql::commit(tx).await.context("begin a return")
    }

    /// The ledger has given the session up, so the old rows are the transcript.
    pub(crate) async fn finish_return(&self, session_id: &str) -> Result<()> {
        let mut tried = 0;
        loop {
            tried += 1;
            match self.unmark_returned(session_id).await {
                Err(error) if tried < TRIES => {
                    tracing::warn!(
                        session_id,
                        error = format!("{error:#}"),
                        "return not marked"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                done => return done,
            }
        }
    }

    async fn unmark_returned(&self, session_id: &str) -> Result<()> {
        let db = self.sqlite();
        let mut tx = sql::immediate(&db.pool, "settings::finish_return").await?;
        sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) VALUES ($1, 'true', $2) \
             ON CONFLICT(key) DO UPDATE SET updated_at_ms = excluded.updated_at_ms",
        )
        .bind(returned_key(session_id))
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&mut *tx)
        .await
        .context("note a transcript that came back")?;
        sql::query("DELETE FROM settings WHERE key = $1")
            .bind(mark_key(session_id))
            .execute(&mut *tx)
            .await
            .context("remove the mark of a transcript that came back")?;
        sql::commit(tx).await.context("finish a return")
    }

    /// An earlier release marked a transcript as moved and forgot its return in two
    /// commits. A stop between them left both, and then the session could not follow.
    /// Only a return that is outdated makes this wait for the writer.
    pub(super) async fn forget_outdated_returns(&self) -> Result<()> {
        let db = self.sqlite();
        let outdated: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM settings back \
             JOIN settings mark ON mark.key = $2 || substr(back.key, length($1) + 1) \
             WHERE substr(back.key, 1, length($1)) = $1 AND mark.value = $3)",
        )
        .bind(returned_key(""))
        .bind(mark_key(""))
        .bind(MOVED)
        .fetch_one(&db.pool)
        .await
        .context("look for returns of transcripts that moved again")?;
        if !outdated {
            return Ok(());
        }
        sql::query(
            "DELETE FROM settings WHERE substr(key, 1, length($1)) = $1 \
             AND EXISTS(SELECT 1 FROM settings mark \
                 WHERE mark.key = $2 || substr(settings.key, length($1) + 1) \
                 AND mark.value = $3)",
        )
        .bind(returned_key(""))
        .bind(mark_key(""))
        .bind(MOVED)
        .execute(&db.pool)
        .await
        .context("forget the returns of transcripts that moved again")?;
        Ok(())
    }

    /// Whether the session came back and did not move again.
    pub(super) async fn has_returned(&self, session_id: &str) -> Result<bool> {
        let db = self.sqlite();
        sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1)")
            .bind(returned_key(session_id))
            .fetch_one(&db.pool)
            .await
            .context("ask whether a transcript came back")
    }
}
