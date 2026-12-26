//! The turns of a transcript, for the cache facts.

use std::collections::HashSet;

use anyhow::{Context as _, Result};
use serde_json::Value;

use super::{BackfillState, ProjectionMode, Turn, Window, retained_since};
use crate::store::Store;
use crate::store::observed_sql as sql;
use crate::store::transcript_steps::{Segments, TURN_END};
use crate::store::transcripts::{Find, Row, Transcript};

/// What one step of the backfill found.
pub(super) struct Scan {
    pub(super) rows: usize,
    pub(super) turns: Vec<(String, Turn)>,
    /// The session and the sequence it got to.
    pub(super) cursor: (String, i64),
    pub(super) completed: bool,
}

pub(super) const KNOWN_PG: &str = "SELECT f.turn_end_seq FROM turn_cache_facts f \
     JOIN sessions s ON s.id = f.session_id \
     WHERE s.id = $1 AND f.session_created_at_ms = \
     round(extract(epoch FROM s.created_at) * 1000)::bigint";
const KNOWN_SQLITE: &str = "SELECT turn_end_seq FROM turn_cache_facts \
     WHERE session_id = $1 AND session_created_at_ms = $2";

macro_rules! all {
    ($store:expr, $query:expr $(, $value:expr)*) => {
        sql::query_as($query)$(.bind($value))*.fetch_all(&$store.sqlite().pool).await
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

/// The turn that ends at `end`, `None` when no turn ends there.
pub(super) async fn ended(
    rows: &mut Transcript<'_>,
    segments: &Segments,
    end: u64,
) -> Result<Option<Turn>> {
    let end = rows.row(end).await?;
    match end.filter(|row| row.text("/kind") == Some("turn_end")) {
        Some(end) => Ok(Some(turn(rows, segments, end).await?)),
        None => Ok(None),
    }
}

/// The turns among the rows of `page` that are not in `known` and not older
/// than `cutoff_ms`, how many rows that were, and the last of a full page.
pub(super) async fn missing(
    rows: &mut Transcript<'_>,
    segments: &Segments,
    known: &[(i64,)],
    cutoff_ms: i64,
    page: &Find<'_>,
) -> Result<(Vec<Turn>, usize, Option<i64>)> {
    let known: HashSet<i64> = known.iter().map(|(seq,)| *seq).collect();
    let found = rows.outline(page).await?;
    let mut turns = Vec::new();
    for row in &found {
        if row.event.as_deref() != Some("turn_end")
            || row.at_ms < cutoff_ms
            || known.contains(&i64::try_from(row.seq)?)
        {
            continue;
        }
        let turn = ended(rows, segments, row.seq).await?;
        turns.push(turn.context("a turn end is gone")?);
    }
    let full = found.len() == page.limit;
    let last = found.last().filter(|_| full);
    let last = last.map(|row| i64::try_from(row.seq)).transpose()?;
    Ok((turns, found.len(), last))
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
            ended(&mut rows, &segments, turn_end).await?
        };
        let Some(turn) = turn else {
            return Ok(false);
        };
        let mode = if live {
            ProjectionMode::Live
        } else {
            ProjectionMode::Replay
        };
        self.write_turn(session_id, turn, mode).await
    }

    /// Record the turns without a fact, before a clear or purge takes their rows
    /// out of the ledger. When `evals.sqlite` cannot take them, they go to the
    /// table of earlier releases in the main database: the next start copies it.
    pub(in crate::store) async fn project_missing_turns(&self, session_id: &str) -> Result<()> {
        let Err(error) = self.keep_missing_turns(session_id, false).await else {
            return Ok(());
        };
        tracing::warn!(
            error = %format_args!("{error:#}"),
            session = %session_id,
            "the facts of turns go to the main database until the next start"
        );
        self.keep_missing_turns(session_id, true).await
    }

    async fn keep_missing_turns(&self, session_id: &str, in_main: bool) -> Result<()> {
        let db = self.sqlite();
        let segments = self.agent_segments(session_id).await?;
        // Evals may be unreadable. The copy keeps the facts that are there.
        let known = if in_main {
            self.known_turns_in(session_id, &[&db.pool]).await?
        } else {
            self.known_turns(session_id).await?
        };
        let ends = Find {
            kinds: &[TURN_END],
            ..Find::default()
        };
        let (turns, _, _) = {
            let mut rows = self.transcript(session_id).await?;
            missing(&mut rows, &segments, &known, retained_since(), &ends).await?
        };
        if turns.is_empty() {
            return Ok(());
        }
        let turns = turns.into_iter().map(|turn| (session_id.to_owned(), turn));
        let ready = db
            .ready_turn_facts(turns, ProjectionMode::BackfillMissing)
            .await?;
        let facts = if in_main {
            &db.pool
        } else {
            self.turn_facts().await?.writer()
        };
        db.write_turn_facts(facts, &ready).await?;
        Ok(())
    }

    /// How many turns that ended from `since_ms` until before `until_ms`, of the
    /// sessions in the ledger, lack their cache facts. Who reads only the main
    /// Store cannot tell: `events` does not have those turns. The fact follows
    /// the turn, so leave out the last minutes.
    ///
    /// It writes nothing, and works on [`Store::connect_read_only`] after
    /// [`Store::locate_transcripts`]. It reads one session after the other, so
    /// do not ask often.
    ///
    /// # Errors
    /// When the ledger or one of the transcripts cannot be read. The number is
    /// unknown then.
    pub async fn moved_turns_without_facts(&self, since_ms: i64, until_ms: i64) -> Result<usize> {
        let ends = Find {
            kinds: &[TURN_END],
            ..Find::default()
        };
        let mut missing = 0;
        for session in self.sessions_beside_main().await? {
            let found = self.transcript(&session).await?.outline(&ends).await?;
            // After the rows, or a turn that ends meanwhile would seem to lack them.
            let known = self.known_turns(&session).await?;
            let known: HashSet<i64> = known.into_iter().map(|(seq,)| seq).collect();
            for row in found {
                let asked = (since_ms..until_ms).contains(&row.at_ms);
                if asked && !known.contains(&i64::try_from(row.seq)?) {
                    missing += 1;
                }
            }
        }
        Ok(missing)
    }

    /// Also those that only the main database has: who reads beside the Controller
    /// copies nothing.
    async fn known_turns(&self, session_id: &str) -> Result<Vec<(i64,)>> {
        let main = &self.sqlite().pool;
        let places = [main, self.facts_beside(main).await?];
        self.known_turns_in(session_id, &places).await
    }

    async fn known_turns_in(
        &self,
        session_id: &str,
        places: &[&sqlx::SqlitePool],
    ) -> Result<Vec<(i64,)>> {
        let created: Option<i64> =
            sql::query_scalar("SELECT created_at_ms FROM sessions WHERE id = $1")
                .bind(session_id)
                .fetch_optional(&self.sqlite().pool)
                .await?;
        let mut turns = Vec::new();
        for place in places {
            let known = sql::query_as::<_, (i64,)>(KNOWN_SQLITE).bind(session_id);
            turns.extend(known.bind(created).fetch_all(*place).await?);
        }
        Ok(turns)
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
        let known = self.known_turns(session).await?;
        let segments = self.agent_segments(session).await?;
        let mut rows = self.transcript(session).await?;
        let (turns, seen, last) = missing(&mut rows, &segments, &known, cutoff_ms, page).await?;
        scan.rows += seen;
        scan.turns
            .extend(turns.into_iter().map(|turn| (session.to_owned(), turn)));
        Ok(last)
    }
}
