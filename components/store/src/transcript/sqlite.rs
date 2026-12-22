//! The transcript tables in `home.sqlite3`.
//!
//! The functions that write take the connection of an open [`CoreTx`] and
//! refuse any other. They never begin or commit a transaction, so an actor
//! transition can consume a decision, or add a row, in the commit that acts
//! on it.

use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

use super::position::Position;
use super::record::{
    AppliedOp, Commit, Consumption, Decision, Owner, RowWrite, SessionCommit, StoredRow,
    StoredSession, TranscriptRecord,
};
use crate::actor_ledger::{CoreTables, CoreTx, HomeWriter};
use crate::persistence::blocks::OpenKind;

/// Operations a restarted writer still recognizes in each session.
pub const RECENT_OPS: usize = 256;

fn sql_int(value: u64) -> Result<i64> {
    i64::try_from(value).context("sequence exceeds the SQLite range")
}

fn seq(value: i64) -> Result<u64> {
    u64::try_from(value).context("negative stored sequence")
}

fn open_name(kind: OpenKind) -> &'static str {
    match kind {
        OpenKind::Text => "text",
        OpenKind::Tool => "tool",
    }
}

/// The transcript's tables in the ledger. Install them at each start with
/// [`HomeWriter::install_core`].
pub struct TranscriptTables;

impl CoreTables for TranscriptTables {
    const NAME: &'static str = "transcript";
    const STEPS: &'static [&'static str] = &[include_str!("schema.sql")];
}

impl TranscriptRecord for HomeWriter {
    fn load(&mut self, session_id: &str) -> Result<Option<StoredSession>> {
        self.core(|tx: &CoreTx<'_, TranscriptTables>| load(tx, session_id))
    }

    /// Success means durable, and the writer acknowledges worker events on
    /// it. `atomically` refuses to run inside an open commit, which could
    /// still roll back after this returns.
    fn commit(&mut self, commit: &Commit) -> Result<()> {
        self.atomically(|home| home.core(|tx: &CoreTx<'_, TranscriptTables>| apply(tx, commit)))
    }
}

fn ensure_open(tx: &Connection) -> Result<()> {
    ensure!(
        !tx.is_autocommit(),
        "transcript write outside a transaction"
    );
    Ok(())
}

/// Apply one group commit. Repeating it changes nothing.
pub fn apply(tx: &Connection, commit: &Commit) -> Result<()> {
    ensure_open(tx)?;
    for session in &commit.sessions {
        apply_session(tx, session, commit.at_ms)
            .with_context(|| format!("transcript commit of {}", session.session_id))?;
    }
    Ok(())
}

fn apply_session(tx: &Connection, commit: &SessionCommit, at_ms: i64) -> Result<()> {
    let id = &commit.session_id;
    let frozen = tx
        .query_row(
            "SELECT freeze_floor FROM core_transcript_sessions WHERE session_id=?",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0);
    let floor = sql_int(commit.freeze_floor)?;
    tx.execute(
        "INSERT INTO core_transcript_sessions(session_id,next_seq,freeze_floor) VALUES(?1,?2,?3)
         ON CONFLICT(session_id) DO UPDATE SET next_seq=max(next_seq,excluded.next_seq),
         freeze_floor=max(freeze_floor,excluded.freeze_floor)",
        params![id, sql_int(commit.next_seq)?, floor],
    )?;
    for cleared in &commit.cleared {
        let before = sql_int(cleared.before)?;
        tx.execute(
            "DELETE FROM core_transcript_rows WHERE session_id=? AND seq>=? AND seq<?",
            params![id, sql_int(cleared.keep_below)?, before],
        )?;
        tx.execute(
            "UPDATE core_transcript_sessions SET cleared_before=max(cleared_before,?2)
             WHERE session_id=?1",
            params![id, before],
        )?;
    }
    for row in &commit.rows {
        apply_row(tx, id, row, frozen, at_ms).with_context(|| format!("row {}", row.seq))?;
    }
    for position in &commit.positions {
        tx.execute(
            "INSERT INTO core_transcript_positions VALUES(?,?,?)
             ON CONFLICT DO UPDATE SET durable_seq=max(durable_seq,excluded.durable_seq)",
            params![id, position.worker_epoch, sql_int(position.durable)?],
        )?;
    }
    for skipped in &commit.skipped {
        tx.execute(
            "INSERT INTO core_transcript_skipped VALUES(?,?,?,?,?,?) ON CONFLICT DO NOTHING",
            params![
                id,
                skipped.worker_epoch,
                sql_int(skipped.first)?,
                sql_int(skipped.through)?,
                skipped.reason.as_str(),
                at_ms
            ],
        )?;
    }
    for decision in &commit.decisions {
        tx.execute(
            "INSERT INTO core_transcript_inbox(session_id,source,row_seq,decision,created_at_ms)
             VALUES(?,?,?,?,?) ON CONFLICT(session_id,source) DO NOTHING",
            params![
                id,
                decision.source,
                sql_int(decision.row_seq)?,
                serde_json::to_string(&decision.kind)?,
                at_ms
            ],
        )?;
    }
    for op in &commit.ops {
        tx.execute(
            "INSERT INTO core_transcript_ops(session_id,op_id,seq) VALUES(?,?,?)
             ON CONFLICT(session_id,op_id) DO NOTHING",
            params![id, op.op_id, sql_int(op.seq)?],
        )?;
    }
    Ok(())
}

fn apply_row(
    tx: &Connection,
    session_id: &str,
    row: &RowWrite,
    frozen: i64,
    at_ms: i64,
) -> Result<()> {
    let at = sql_int(row.seq)?;
    let open = row.open.map(open_name);
    let Some(payload) = &row.payload else {
        ensure!(
            tx.execute(
                "UPDATE core_transcript_rows SET open_kind=?,updated_at_ms=? WHERE session_id=? AND seq=?",
                params![open, at_ms, session_id, at],
            )? == 1,
            "the row to close is not stored"
        );
        return Ok(());
    };
    let payload = serde_json::to_string(payload)?;
    if at < frozen {
        // A repeated commit may bring the same content again.
        let same: Option<bool> = tx
            .query_row(
                "SELECT payload=? FROM core_transcript_rows WHERE session_id=? AND seq=?",
                params![payload, session_id, at],
                |row| row.get(0),
            )
            .optional()?;
        ensure!(
            same == Some(true),
            "the row belongs to a frozen fork prefix"
        );
    }
    let consumed = row.consumed.as_ref();
    let first = consumed.map(|range| sql_int(range.first)).transpose()?;
    let last = consumed.map(|range| sql_int(range.last)).transpose()?;
    tx.execute(
        "INSERT INTO core_transcript_rows VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)
         ON CONFLICT(session_id,seq) DO UPDATE SET
         open_kind=excluded.open_kind,anchor_key=excluded.anchor_key,payload=excluded.payload,
         first_runtime_seq=CASE
             WHEN excluded.worker_epoch IS NULL THEN first_runtime_seq
             WHEN worker_epoch IS excluded.worker_epoch
                 THEN min(first_runtime_seq,excluded.first_runtime_seq)
             ELSE excluded.first_runtime_seq END,
         last_runtime_seq=coalesce(excluded.last_runtime_seq,last_runtime_seq),
         worker_epoch=coalesce(excluded.worker_epoch,worker_epoch),
         updated_at_ms=excluded.updated_at_ms",
        params![
            session_id,
            at,
            open,
            row.anchor_key,
            consumed.map(|range| &range.worker_epoch),
            first,
            last,
            payload,
            at_ms
        ],
    )?;
    Ok(())
}

/// The state a writer resumes from.
pub fn load(db: &Connection, session_id: &str) -> Result<Option<StoredSession>> {
    let Some((next_seq, freeze_floor)) = db
        .query_row(
            "SELECT next_seq,freeze_floor FROM core_transcript_sessions WHERE session_id=?",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut stored = StoredSession {
        next_seq: seq(next_seq)?,
        freeze_floor: seq(freeze_floor)?,
        ..StoredSession::default()
    };
    let mut open = db.prepare_cached(
        "SELECT seq,open_kind,payload FROM core_transcript_rows
         WHERE session_id=? AND open_kind IS NOT NULL ORDER BY seq",
    )?;
    let mut rows = open.query([session_id])?;
    while let Some(row) = rows.next()? {
        stored.open_rows.push(StoredRow {
            seq: seq(row.get(0)?)?,
            open: match row.get_ref(1)?.as_str()? {
                "text" => OpenKind::Text,
                _ => OpenKind::Tool,
            },
            payload: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
        });
    }
    let mut anchors = db.prepare_cached(
        "SELECT anchor_key,max(seq) FROM core_transcript_rows
         WHERE session_id=?1 AND anchor_key IS NOT NULL AND seq>=
             (SELECT cleared_before FROM core_transcript_sessions WHERE session_id=?1)
         GROUP BY anchor_key",
    )?;
    let mut rows = anchors.query([session_id])?;
    while let Some(row) = rows.next()? {
        stored.anchors.push((row.get(0)?, seq(row.get(1)?)?));
    }
    let mut positions = db.prepare_cached(
        "SELECT worker_epoch,durable_seq FROM core_transcript_positions WHERE session_id=?",
    )?;
    let mut rows = positions.query([session_id])?;
    while let Some(row) = rows.next()? {
        stored.positions.push(Position {
            worker_epoch: row.get(0)?,
            durable: seq(row.get(1)?)?,
        });
    }
    let mut ops = db.prepare_cached(
        "SELECT op_id,seq FROM core_transcript_ops WHERE session_id=? ORDER BY id DESC LIMIT ?",
    )?;
    let mut rows = ops.query(params![session_id, i64::try_from(RECENT_OPS)?])?;
    while let Some(row) = rows.next()? {
        stored.ops.push(AppliedOp {
            op_id: row.get(0)?,
            seq: seq(row.get(1)?)?,
        });
    }
    stored.ops.reverse();
    Ok(Some(stored))
}

/// Delete a session's transcript with its positions and inbox. Refused while
/// a fork may read some of its rows.
pub fn delete(tx: &Connection, session_id: &str) -> Result<()> {
    ensure_open(tx)?;
    let frozen: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_transcript_sessions s JOIN core_transcript_rows r
         ON r.session_id=s.session_id AND r.seq<s.freeze_floor WHERE s.session_id=?)",
        [session_id],
        |row| row.get(0),
    )?;
    ensure!(!frozen, "a fork may still read rows of {session_id}");
    tx.execute(
        "DELETE FROM core_transcript_sessions WHERE session_id=?",
        [session_id],
    )?;
    Ok(())
}

/// The decisions `owner` has not consumed, in commit order after `after`.
pub fn pending(db: &Connection, owner: Owner, after: i64, limit: u32) -> Result<Vec<Decision>> {
    let mut query = db.prepare_cached(
        "SELECT id,i.session_id,source,row_seq,decision,created_at_ms
         FROM core_transcript_inbox i JOIN core_transcript_sessions s USING(session_id)
         WHERE consumed_at_ms IS NULL AND id>? AND owner=? ORDER BY id LIMIT ?",
    )?;
    let mut rows = query.query(params![after, owner.as_str(), limit])?;
    let mut decisions = Vec::new();
    while let Some(row) = rows.next()? {
        decisions.push(Decision {
            id: row.get(0)?,
            session_id: row.get(1)?,
            source: row.get(2)?,
            row_seq: seq(row.get(3)?)?,
            kind: serde_json::from_str(row.get_ref(4)?.as_str()?)?,
            created_at_ms: row.get(5)?,
        });
    }
    Ok(decisions)
}

/// Mark a decision consumed by `owner`. Only [`Consumption::First`] may act,
/// and its effects belong in this same transaction.
pub fn consume(tx: &Connection, id: i64, owner: Owner, at_ms: i64) -> Result<Consumption> {
    ensure_open(tx)?;
    let consumed: Option<bool> = tx
        .query_row(
            "SELECT consumed_at_ms IS NOT NULL
             FROM core_transcript_inbox JOIN core_transcript_sessions USING(session_id)
             WHERE id=? AND (owner=? OR consumed_at_ms IS NOT NULL)",
            params![id, owner.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match consumed {
        None => Consumption::Refused,
        Some(true) => Consumption::Repeated,
        Some(false) => {
            tx.execute(
                "UPDATE core_transcript_inbox SET consumed_at_ms=? WHERE id=?",
                params![at_ms, id],
            )?;
            Consumption::First
        }
    })
}

/// Hand a session's decisions to another owner, including the ones it has not
/// consumed. Returns whether `to` owns the session afterwards.
pub fn transfer(tx: &Connection, session_id: &str, from: Owner, to: Owner) -> Result<bool> {
    ensure_open(tx)?;
    tx.execute(
        "UPDATE core_transcript_sessions SET owner=? WHERE session_id=? AND owner=?",
        params![to.as_str(), session_id, from.as_str()],
    )?;
    Ok(tx
        .query_row(
            "SELECT owner=? FROM core_transcript_sessions WHERE session_id=?",
            params![to.as_str(), session_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Forget consumed decisions. Keep them longer than any commit is repeated,
/// or a repeated commit would raise them again.
pub fn prune_consumed(tx: &Connection, before_ms: i64) -> Result<usize> {
    ensure_open(tx)?;
    Ok(tx.execute(
        "DELETE FROM core_transcript_inbox WHERE consumed_at_ms<?",
        [before_ms],
    )?)
}
