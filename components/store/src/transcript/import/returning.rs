//! The way back: a transcript goes from the ledger to the main Store while the
//! Controller serves the session.
//!
//! As in a move, everything that takes long happens before the session's gate is
//! taken. The old rows are made the same as the ledger's while nobody reads
//! them. Under the gate the ledger's rows are read once more, and only those
//! that changed are written. The commit in which the ledger gives the session up
//! decides. What it still has then counts for nothing, like an import that was
//! not finished, and [`drop_copy`] removes it.

use std::collections::HashMap;

use super::*;
use crate::store::transcripts::MainTranscriptState;

/// How much a step of [`drop_copy`] deletes at most.
const DROP_ROWS: i64 = 500;

/// A session whose rows are in the main Store again, and that the ledger still
/// keeps. Dropped, it changes nothing.
pub struct Returning {
    store: Store,
    ledger: Ledger,
    session_id: String,
    /// What the main Store has of each row.
    rows: HashMap<u64, (i64, String)>,
    end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Returned {
    pub rows: u64,
    /// Rows below belong to forks.
    pub freeze_floor: u64,
}

/// A row that the main Store does not have like this.
struct Newer {
    row: OldRow,
    digest: String,
}

/// The rows from `from` on, up to about a step, and the sequence after them.
/// Content is only given for those that are not in `known`.
fn step(
    db: &Connection,
    cas: &LocalCas,
    session_id: &str,
    from: u64,
    known: &HashMap<u64, (i64, String)>,
) -> Result<(Vec<u64>, Vec<Newer>, Option<u64>)> {
    let mut query = db.prepare_cached(
        "SELECT seq,created_at_ms,payload,object FROM core_transcript_rows
         WHERE session_id=? AND seq>=? ORDER BY seq",
    )?;
    let mut stored = query.query(params![session_id, sql_int(from)?])?;
    let (mut seen, mut newer, mut size) = (Vec::new(), Vec::new(), 0);
    while size < STEP_BYTES {
        let Some(held) = stored.next()? else {
            return Ok((seen, newer, None));
        };
        let (at, at_ms) = (seq(held.get(0)?)?, held.get(1)?);
        let inline = held.get_ref(2)?.as_str_or_null()?;
        // An Object is named by the digest of its content.
        let digest = if let Some(payload) = inline {
            size += payload.len();
            crate::digest::hex_sha256(payload.as_bytes())
        } else {
            held.get(3)?
        };
        seen.push(at);
        if known
            .get(&at)
            .is_some_and(|(at, known)| *at == at_ms && *known == digest)
        {
            continue;
        }
        let payload = if let Some(payload) = inline {
            payload.to_owned()
        } else {
            let content = String::from_utf8(cas.read(&digest)?)?;
            size += content.len();
            content
        };
        let row = OldRow {
            seq: at,
            at_ms,
            payload,
        };
        newer.push(Newer { row, digest });
    }
    let next = seen.last().map(|seq| seq + 1);
    Ok((seen, newer, next))
}

impl Returning {
    /// Copy the transcript, without any gate and while the session goes on.
    /// `None` when the ledger does not keep it.
    pub async fn begin(
        pace: &Pace,
        store: &Store,
        ledger: &Ledger,
        session_id: &str,
    ) -> Result<Option<Self>> {
        if !super::moving::asks_moved(ledger, session_id).await? {
            return Ok(None);
        }
        let mut returning = Self {
            store: store.clone(),
            ledger: ledger.clone(),
            session_id: session_id.to_owned(),
            rows: HashMap::new(),
            end: 0,
        };
        returning.ready().await?;
        let mut from = 0;
        loop {
            let began = Instant::now();
            let (_, newer, next) = returning.step(from).await?;
            let rows: Vec<_> = newer.iter().map(|newer| newer.row.clone()).collect();
            store.renew_old_rows(session_id, from, next, &rows).await?;
            returning.know(newer);
            let Some(next) = next else {
                break;
            };
            from = next;
            pace.rest(began).await?;
        }
        Ok(Some(returning))
    }

    async fn step(&mut self, from: u64) -> Result<(Vec<u64>, Vec<Newer>, Option<u64>)> {
        let (id, known) = (self.session_id.clone(), std::mem::take(&mut self.rows));
        let work = move |db: &Connection, cas: &LocalCas| {
            let found = step(db, cas, &id, from, &known);
            Ok((found, known))
        };
        let (found, known) = super::moving::read(&self.ledger, work).await?;
        self.rows = known;
        found
    }

    fn know(&mut self, newer: Vec<Newer>) {
        for Newer { row, digest } in newer {
            self.end = self.end.max(row.seq + 1);
            self.rows.insert(row.seq, (row.at_ms, digest));
        }
    }

    /// Whether anything speaks against it, as far as the databases know.
    async fn ready(&self) -> Result<MainTranscriptState> {
        let id = &self.session_id;
        let state = self.store.main_transcript_state(id).await?;
        ensure!(!state.clearing, "the conversation is being cleared; retry");
        ensure!(!state.head.forking, "a fork of the session is being made");
        ensure!(!state.head.advancing, "the session is changing its agent");
        Ok(state)
    }

    /// Write what the ledger got since the last look. `false` when that is more
    /// than about `limit` bytes: then a part is still left.
    ///
    /// # Errors
    /// When rows are gone. Begin anew then.
    pub async fn catch_up(&mut self, limit: Option<usize>) -> Result<bool> {
        let mut left = limit.unwrap_or(usize::MAX);
        let (mut from, mut rows) = (0, 0);
        loop {
            let (seen, newer, next) = self.step(from).await?;
            rows += seen.len();
            for newer in newer {
                let row = std::slice::from_ref(&newer.row);
                if !super::moving::fits(row, &mut left) {
                    return Ok(false);
                }
                let at = newer.row.seq;
                let store = &self.store;
                store
                    .renew_old_rows(&self.session_id, at, Some(at + 1), row)
                    .await?;
                self.know(vec![newer]);
            }
            let Some(next) = next else {
                break;
            };
            from = next;
        }
        ensure!(
            rows == self.rows.len(),
            "rows of the transcript are gone since it was copied"
        );
        Ok(true)
    }

    /// Give the session back, under its gate and right after a
    /// [`Self::catch_up`], with nothing running and every row in the ledger and
    /// applied.
    ///
    /// # Errors
    /// Says whether the ledger still keeps the session.
    pub async fn settle(self) -> Result<Returned, Unsealed> {
        let state = self.ready().await?;
        let rows = self.store.transcript_row_count(&self.session_id).await?;
        let known = u64::try_from(self.rows.len()).map_err(anyhow::Error::from)?;
        if rows != known {
            let error = anyhow::anyhow!("there are {rows} old rows, and {known} were copied");
            return Err(Unsealed::Kept(error));
        }
        let head = state.head;
        let (id, next) = (self.session_id.clone(), head.next_seq);
        let anchors = move |db: &Connection, _: &LocalCas| {
            check(db, &id, next, known)?;
            let sql = "SELECT anchor_key,max(seq) FROM core_transcript_rows
                       WHERE session_id=? AND anchor_key IS NOT NULL GROUP BY anchor_key";
            let mut query = db.prepare_cached(sql)?;
            let mut rows = query.query([&id])?;
            let mut anchors = Vec::new();
            while let Some(row) = rows.next()? {
                anchors.push((row.get(0)?, seq(row.get(1)?)?));
            }
            Ok(anchors)
        };
        let mut anchors: Vec<(String, u64)> = super::moving::read(&self.ledger, anchors).await?;
        anchors.retain(|(key, seq)| head.anchors.get(key) != Some(seq));
        let Self {
            store,
            ledger,
            session_id,
            ..
        } = self;
        if let Err(error) = store.begin_return(&session_id, &anchors).await {
            return Err(kept(&store, &session_id, error).await);
        }
        #[cfg(any(test, feature = "test-support"))]
        crate::store::fixtures::SqliteWriteLatch::pause("transcript::returning").await;
        let id = session_id.clone();
        let give_up = move |tx: &Tx<'_>| give_up(tx, &id, next, known);
        let commit = ledger.core(WriteClass::Command, give_up);
        let answer = match tokio::time::timeout(super::moving::ANSWER, commit).await {
            Ok(answer) => answer,
            Err(late) => return Err(Unsealed::Unknown(late.into())),
        };
        #[cfg(any(test, feature = "test-support"))]
        crate::store::fixtures::SqliteWriteLatch::pause("transcript::returned").await;
        if let Err(error) = answer {
            match super::moving::asks_moved(&ledger, &session_id).await {
                Ok(false) => {}
                Ok(true) => return Err(kept(&store, &session_id, error).await),
                Err(silent) => return Err(Unsealed::Unknown(error.context(format!("{silent:#}")))),
            }
        }
        // Until the mark is gone the Store takes no Clear and no fork.
        let done = store.finish_return(&session_id).await;
        done.map_err(Unsealed::Unknown)?;
        Ok(Returned {
            rows,
            freeze_floor: head.freeze_floor,
        })
    }
}

/// The ledger still keeps the session, so the mark has to say it.
async fn kept(store: &Store, session_id: &str, error: anyhow::Error) -> Unsealed {
    match store.mark_transcript(session_id, true).await {
        Ok(()) => Unsealed::Kept(error),
        Err(mark) => Unsealed::Unknown(error.context(format!("{mark:#}"))),
    }
}

/// Whether the ledger may give the session up, when the main Store has applied
/// every event before `next`.
fn check(db: &Connection, session_id: &str, next: u64, known: u64) -> Result<()> {
    let stored: Option<(i64, i64, bool, bool)> = db
        .prepare_cached(
            "SELECT next_seq,
                 (SELECT count(*) FROM core_transcript_rows r WHERE r.session_id=s.session_id),
                 EXISTS(SELECT 1 FROM core_transcript_forks f
                     WHERE f.session_id=s.session_id AND f.from_seq<s.cleared_before),
                 EXISTS(SELECT 1 FROM core_transcript_inbox i
                     WHERE i.session_id=s.session_id AND consumed_at_ms IS NULL)
             FROM core_transcript_sessions s
             WHERE session_id=? AND NOT importing AND deleted_at_ms IS NULL",
        )?
        .query_row([session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let (end, rows, cleared, waiting) =
        stored.context("the ledger does not keep this transcript")?;
    ensure!(
        seq(end)? == next,
        "the ledger ends at {end}, but the main Store has applied the events before {next}"
    );
    // The main Store has no place for them beside the session's own.
    ensure!(!cleared, "a fork shows rows from before a Clear");
    ensure!(
        u64::try_from(rows)? == known,
        "the ledger has {rows} rows, and {known} were copied"
    );
    ensure!(!waiting, "decisions of the ledger are not applied");
    Ok(())
}

/// The commit that decides. The rows stay for now, as those of an import that
/// did not finish. What this session itself reads as a fork stays held.
fn give_up(tx: &Tx<'_>, session_id: &str, next: u64, known: u64) -> Result<()> {
    check(tx, session_id, next, known)?;
    sqlite::forget_progress(tx, session_id)?;
    tx.execute(
        "DELETE FROM core_transcript_forks WHERE session_id=?",
        [session_id],
    )?;
    tx.execute(
        "UPDATE core_transcript_sessions SET importing=1,next_seq=0,freeze_floor=0,
             cleared_before=0,projection='{}' WHERE session_id=?",
        [session_id],
    )?;
    Ok(())
}

/// The sessions that the ledger has only a copy of, which nobody reads. While
/// there is one, no image is collected.
pub fn copies(db: &Connection) -> Result<Vec<String>> {
    let installed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='core_transcript_sessions')",
        [],
        |row| row.get(0),
    )?;
    if !installed {
        return Ok(Vec::new());
    }
    let sql = "SELECT session_id FROM core_transcript_sessions WHERE importing ORDER BY session_id";
    let mut query = db.prepare(sql)?;
    let ids = query.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// Delete the copy that a move or a return left. Does nothing to a session that
/// the ledger keeps. Repeating it does no harm; nobody may be moving the
/// session.
pub async fn drop_copy(pace: &Pace, ledger: &Ledger, session_id: &str) -> Result<()> {
    loop {
        let began = Instant::now();
        let id = session_id.to_owned();
        let part = move |tx: &Tx<'_>| sqlite::drop_import(tx, &id, DROP_ROWS);
        let bytes = STEP_BYTES;
        if ledger.core(WriteClass::Background { bytes }, part).await? {
            return Ok(());
        }
        pace.rest(began).await?;
    }
}
