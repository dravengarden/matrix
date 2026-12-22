//! The turns of a transcript, for the cache facts.

use std::collections::HashSet;

use anyhow::{Context as _, Result};
use serde_json::Value;

use super::{BackfillState, ProjectionMode, Segments, Turn, Window};
use crate::store::observed_sql as sql;
use crate::store::transcripts::{Find, Row, Transcript};
use crate::store::{StorageBackend, Store};

/// What one step of the backfill found.
pub(super) struct Scan {
    pub(super) rows: usize,
    pub(super) turns: Vec<(String, Turn)>,
    /// The session and the sequence it got to.
    pub(super) cursor: (String, i64),
    pub(super) completed: bool,
}

macro_rules! all {
    ($store:expr, $query:expr $(, $value:expr)*) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as($query)$(.bind($value))*.fetch_all(&db.pool).await
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as($query)$(.bind($value))*.fetch_all(&db.pool).await
            }
        }
    };
}

async fn turn(rows: &mut Transcript<'_>, segments: &Segments, end: Row) -> Result<Turn> {
    let usage = end.payload.get("usage").filter(|value| !value.is_null());
    Ok(Turn {
        seq: i64::try_from(end.seq)?,
        at_ms: end.at_ms,
        stop_reason: end.text("/stop_reason").unwrap_or("unknown").to_owned(),
        usage: usage.and_then(|value: &Value| serde_json::from_value(value.clone()).ok()),
        window: Window::read(rows, segments, end.seq).await?,
    })
}

impl Store {
    /// Record the cache facts of the turn that ends at `turn_end`, from the
    /// session's transcript. For a session in the ledger, which cannot do it in
    /// the commit of the row; repeating it is safe.
    ///
    /// `live`: the turn has just ended, so what the session runs now is what ran
    /// the turn. Say so only for a row that was not there before.
    ///
    /// # Errors
    /// When the transcript cannot be read, or the fact not written.
    pub async fn project_turn_end(
        &self,
        session_id: &str,
        turn_end: u64,
        live: bool,
    ) -> Result<bool> {
        let segments = self.agent_segments(session_id).await?;
        let turn = {
            let mut rows = self.transcript(session_id).await?;
            let end = rows.row(turn_end).await?;
            let end = end.filter(|row| row.text("/kind") == Some("turn_end"));
            let Some(end) = end else {
                return Ok(false);
            };
            turn(&mut rows, &segments, end).await?
        };
        let mode = if live {
            ProjectionMode::Live
        } else {
            ProjectionMode::Replay
        };
        match &self.backend {
            StorageBackend::Postgres(db) => db.write_turn_cache_fact(session_id, &turn, mode).await,
            StorageBackend::Sqlite(db) => db.write_turn_cache_fact(session_id, &turn, mode).await,
        }
    }

    async fn agent_segments(&self, session_id: &str) -> Result<Segments> {
        let query = "SELECT start_seq, agent_no FROM session_agent_segments \
                     WHERE session_id = $1 ORDER BY start_seq";
        let segments = all!(self, query, session_id).context("read agent segments")?;
        Ok(Segments(segments))
    }

    /// The turns without a fact in the next `limit` rows after the cursor. A
    /// session that cannot be read is passed over: the next start looks again.
    pub(super) async fn unprojected_turns(
        &self,
        state: &BackfillState,
        limit: usize,
        cutoff_ms: i64,
    ) -> Result<Scan> {
        let mut scan = Scan {
            rows: 0,
            turns: Vec::new(),
            cursor: (state.cursor_session_id.clone(), state.cursor_seq),
            completed: false,
        };
        // Sessions without rows count as one, so this is enough of them.
        let query = "SELECT id FROM sessions WHERE id >= $1 ORDER BY id LIMIT $2";
        let sessions: Vec<(String,)> = all!(self, query, &scan.cursor.0, i64::try_from(limit)? + 1)
            .context("list sessions")?;
        let all_listed = sessions.len() <= limit;
        let mut open = false;
        for (session,) in sessions {
            let from = if session == scan.cursor.0 {
                scan.cursor.1.saturating_add(1)
            } else {
                0
            };
            if from == i64::MAX {
                continue;
            }
            if scan.rows >= limit {
                return Ok(scan);
            }
            let page = Find {
                range: u64::try_from(from).unwrap_or(0)..u64::MAX,
                limit: limit - scan.rows,
                ..Find::default()
            };
            let last = match self
                .unprojected_in(&session, &page, cutoff_ms, &mut scan)
                .await
            {
                Ok(last) => last,
                Err(error) => {
                    tracing::warn!(
                        error = %format_args!("{error:#}"),
                        session = %session,
                        "cannot read the turns of a session for turn_cache_facts"
                    );
                    None
                }
            };
            open = last.is_some();
            // The end of a session is beyond any sequence.
            scan.cursor = (session, last.unwrap_or(i64::MAX));
            if !open {
                scan.rows += 1;
            }
        }
        scan.completed = all_listed && !open;
        Ok(scan)
    }

    /// The last sequence of a full page, `None` when the session has no more.
    async fn unprojected_in(
        &self,
        session: &str,
        page: &Find<'_>,
        cutoff_ms: i64,
        scan: &mut Scan,
    ) -> Result<Option<i64>> {
        let query = "SELECT f.turn_end_seq FROM turn_cache_facts f \
                     JOIN sessions s ON s.id = f.session_id WHERE s.id = $1 \
                     AND f.session_created_at_ms = ";
        let created = match &self.backend {
            StorageBackend::Postgres(_) => "round(extract(epoch FROM s.created_at) * 1000)::bigint",
            StorageBackend::Sqlite(_) => "s.created_at_ms",
        };
        let known: Vec<(i64,)> = all!(self, &format!("{query}{created}"), session)?;
        let known: HashSet<i64> = known.into_iter().map(|(seq,)| seq).collect();
        let segments = self.agent_segments(session).await?;
        let mut rows = self.transcript(session).await?;
        let found = rows.outline(page).await?;
        scan.rows += found.len();
        for row in &found {
            if row.event.as_deref() != Some("turn_end")
                || row.at_ms < cutoff_ms
                || known.contains(&i64::try_from(row.seq)?)
            {
                continue;
            }
            let end = rows.row(row.seq).await?.context("a turn end is gone")?;
            let turn = turn(&mut rows, &segments, end).await?;
            scan.turns.push((session.to_owned(), turn));
        }
        let full = found.len() == page.limit;
        let last = found
            .last()
            .filter(|_| full)
            .map(|row| i64::try_from(row.seq));
        Ok(last.transpose()?)
    }
}
