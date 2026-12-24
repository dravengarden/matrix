//! The transcript tables in the home ledger.
//!
//! Functions that write take an open [`CoreTx`]. They never begin or commit a
//! transaction, so an actor transition can consume a decision, or add a row,
//! in the commit that acts on it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};

use super::position::{Position, SkipReason, Skipped};
use super::record::{
    AppliedOp, Body, Commit, Consumption, Decision, DecisionKind, NewDecision, Owner, PageRow,
    Reader, RowWrite, SessionCommit, StoredAnchor, StoredRow, StoredSession, TranscriptRecord,
};
use crate::actor_ledger::{CoreTables, CoreTx, Ledger, LocalCas, ObjectRef, WriteClass};
use crate::artifacts::collect_references;
use crate::persistence::PERSISTED_CMID_KEY;
use crate::persistence::blocks::OpenKind;
use crate::store::runtime_incidents::{self, RowIncident};
pub use crate::store::transcripts::images;
use crate::transcript_anchors::{SUBAGENT_PREFIX, mark_of};

/// Operations a restarted writer still recognizes in each session.
pub const RECENT_OPS: usize = 256;
/// A closed row with more JSON bytes than this is stored as an Object.
pub const LARGE_ROW: usize = 64 * 1024;
/// The same for an open row. It is higher, because every checkpoint of a large
/// open row leaves another Object behind for the collector.
pub const LARGE_OPEN_ROW: usize = 256 * 1024;
/// How long a consumed decision is kept. A commit is repeated within seconds.
pub const CONSUMED_RETENTION_MS: i64 = 7 * 86_400_000;

type Tx<'a> = CoreTx<'a, TranscriptTables>;

pub(super) fn sql_int(value: u64) -> Result<i64> {
    i64::try_from(value).context("sequence exceeds the SQLite range")
}

pub(super) fn seq(value: i64) -> Result<u64> {
    u64::try_from(value).context("negative stored sequence")
}

fn open_name(kind: OpenKind) -> &'static str {
    match kind {
        OpenKind::Text => "text",
        OpenKind::Tool => "tool",
    }
}

/// The transcript's tables in the ledger. Install them at each start with
/// [`Ledger::install_core`].
pub struct TranscriptTables;

impl CoreTables for TranscriptTables {
    const NAME: &'static str = "transcript";
    const STEPS: &'static [&'static str] = &[include_str!("schema.sql")];
}

/// Blocking. An async host uses [`store`].
impl TranscriptRecord for Ledger {
    fn load(&mut self, session_id: &str) -> Result<Option<StoredSession>> {
        self.read(|db| load(db, self.cas(), session_id))
    }

    fn commit(&mut self, commit: &Commit) -> Result<()> {
        let staged = stage(self.cas(), commit)?;
        let commit = commit.clone();
        self.write(class(&commit), move |home| {
            home.core(|tx: &Tx<'_>| apply(tx, &commit, staged))
        })?;
        Ok(())
    }
}

/// A backup does not stop it: the worker would keep its output meanwhile, on
/// some Machines without a limit.
fn class(commit: &Commit) -> WriteClass {
    WriteClass::Stream {
        bytes: commit.bytes,
    }
}

/// Store a commit. Success means durable, and only then may the caller report
/// [`super::writer::TranscriptWriter::settled`]. On an error, also
/// [`crate::actor_ledger::LedgerBusy`], it reports `failed`, and the writer
/// repeats the commit. Returns how many incidents were given up.
pub async fn store(ledger: &Ledger, commit: Arc<Commit>) -> Result<usize> {
    let (cas, large) = (ledger.cas().clone(), commit.clone());
    let staged = tokio::task::spawn_blocking(move || stage(&cas, &large)).await??;
    ledger
        .core(class(&commit), move |tx: &Tx<'_>| {
            apply(tx, &commit, staged)
        })
        .await
}

/// The Objects of a commit's large rows and decisions, by holder.
#[derive(Default)]
pub struct Staged(HashMap<String, ObjectRef>);

/// Whether a row, or a closed row's worth of a decision, of `bytes` is stored outside the ledger file.
#[must_use]
pub const fn is_large(bytes: usize, open: bool) -> bool {
    bytes > if open { LARGE_OPEN_ROW } else { LARGE_ROW }
}

/// Publish the large content of a commit. This writes and syncs files, so it runs
/// before the commit goes to the ledger's writer thread. The result keeps the
/// Objects from the collector until the commit holds them.
pub fn stage(cas: &LocalCas, commit: &Commit) -> Result<Staged> {
    let mut staged = Staged::default();
    for session in &commit.sessions {
        for row in &session.rows {
            let Some(payload) = &row.payload else {
                continue;
            };
            let payload = payload.to_string();
            if is_large(payload.len(), row.open.is_some()) {
                let object = cas.stage(payload.as_bytes())?;
                let holder = row_holder(&session.session_id, sql_int(row.seq)?);
                staged.0.insert(holder, object);
            }
        }
        for decision in &session.decisions {
            let kind = serde_json::to_vec(&decision.kind)?;
            if is_large(kind.len(), false) {
                let holder = decision_holder(&session.session_id, &decision.source);
                staged.0.insert(holder, cas.stage(&kind)?);
            }
        }
    }
    Ok(staged)
}

/// What readers look for in a row, as columns.
pub(super) struct Labels<'a> {
    pub event: Option<&'a str>,
    pub update: Option<&'a str>,
    pub cmid: Option<&'a str>,
}

impl<'a> Labels<'a> {
    pub(super) fn of(content: &'a serde_json::Value) -> Self {
        let text = |value: Option<&'a serde_json::Value>| value.and_then(|value| value.as_str());
        Self {
            event: text(content.get("kind")),
            update: text(content.pointer("/update/sessionUpdate")),
            cmid: text(content.get(PERSISTED_CMID_KEY)),
        }
    }
}

/// What a row's Object is held under.
pub(super) fn row_holder(session_id: &str, seq: i64) -> String {
    format!("{session_id}/{seq}")
}

/// The same for a decision. A source is never a number.
fn decision_holder(session_id: &str, source: &str) -> String {
    format!("{session_id}/{source}")
}

/// The incidents of rows that the ledger does not have yet.
fn new_incidents<'a>(tx: &Tx<'_>, commit: &'a Commit) -> Result<Vec<&'a RowIncident>> {
    let mut new = Vec::new();
    for incident in &commit.incidents {
        let next: Option<i64> = tx
            .prepare_cached("SELECT next_seq FROM core_transcript_sessions WHERE session_id=?")?
            .query_row([&incident.session_id], |row| row.get(0))
            .optional()?;
        if next.is_none_or(|next| sql_int(incident.seq).is_ok_and(|seq| seq >= next)) {
            new.push(incident);
        }
    }
    Ok(new)
}

/// Apply one group commit. Repeating it changes nothing. Returns how many
/// incidents were given up; their rows are stored.
pub fn apply(tx: &Tx<'_>, commit: &Commit, mut staged: Staged) -> Result<usize> {
    let incidents = new_incidents(tx, commit)?;
    let lost = runtime_incidents::store_with_rows(tx, &incidents)?;
    for session in &commit.sessions {
        apply_session(tx, session, &mut staged, commit.at_ms)
            .with_context(|| format!("transcript commit of {}", session.session_id))?;
    }
    Ok(lost)
}

/// What the stored session allows a commit to change.
struct Limits {
    /// Rows below this are frozen.
    frozen: i64,
    /// Rows below this may be gone when a commit is repeated.
    cleared: i64,
}

pub(super) fn apply_session(
    tx: &Tx<'_>,
    commit: &SessionCommit,
    staged: &mut Staged,
    at_ms: i64,
) -> Result<()> {
    let id = &commit.session_id;
    let stored: Option<(i64, i64, bool, bool, i64)> = tx
        .prepare_cached(
            "SELECT freeze_floor,cleared_before,importing,deleted_at_ms IS NOT NULL,next_seq
             FROM core_transcript_sessions WHERE session_id=?",
        )?
        .query_row([id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .optional()?;
    let (frozen, cleared, importing, deleted, next) = stored.unwrap_or_default();
    ensure!(!importing, "the Hub keeps the transcript of this session");
    ensure!(!deleted, "the session is deleted");
    if let Some(from) = commit.continues {
        // A repeated commit finds its own end.
        ensure!(
            next == sql_int(from)? || next == sql_int(commit.next_seq)?,
            "the stored transcript ends at {next}, not at {from}"
        );
    }
    tx.prepare_cached(
        "INSERT INTO core_transcript_sessions(session_id,next_seq,freeze_floor,cleared_before,
             projection)
         VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(session_id) DO UPDATE SET next_seq=max(next_seq,excluded.next_seq),
         freeze_floor=max(freeze_floor,excluded.freeze_floor),
         cleared_before=max(cleared_before,excluded.cleared_before),
         projection=excluded.projection",
    )?
    .execute(params![
        id,
        sql_int(commit.next_seq)?,
        sql_int(commit.freeze_floor)?,
        sql_int(commit.cleared_before.unwrap_or(0))?,
        serde_json::to_string(&commit.projection)?
    ])?;
    for fork in &commit.forks {
        tx.execute(
            "INSERT INTO core_transcript_forks VALUES(?,?,?,?)
             ON CONFLICT DO UPDATE SET from_seq=min(from_seq,excluded.from_seq),
             before_seq=max(before_seq,excluded.before_seq)",
            params![id, fork.fork_id, sql_int(fork.from)?, sql_int(fork.before)?],
        )?;
    }
    let limits = Limits { frozen, cleared };
    for row in &commit.rows {
        let object = staged.0.remove(&row_holder(id, sql_int(row.seq)?));
        apply_row(tx, id, row, object, &limits, at_ms)
            .with_context(|| format!("row {}", row.seq))?;
    }
    for position in &commit.positions {
        tx.prepare_cached(
            "INSERT INTO core_transcript_positions VALUES(?,?,?,?)
             ON CONFLICT DO UPDATE SET durable_seq=max(durable_seq,excluded.durable_seq),
             updated_at_ms=max(updated_at_ms,excluded.updated_at_ms)",
        )?
        .execute(params![
            id,
            position.worker_epoch,
            sql_int(position.durable)?,
            at_ms
        ])?;
    }
    for skipped in &commit.skipped {
        apply_skipped(tx, id, skipped, at_ms)?;
    }
    for decision in &commit.decisions {
        let holder = decision_holder(id, &decision.source);
        apply_decision(tx, id, decision, staged.0.remove(&holder), at_ms)?;
    }
    apply_ops(tx, id, &commit.ops)?;
    if commit.cleared_before.is_some() {
        reclaim(tx, id)?;
    }
    Ok(())
}

/// A range that goes on from a stored one extends it: a refused account can
/// lose thousands of events, one commit after the other.
fn apply_skipped(tx: &Tx<'_>, session_id: &str, skipped: &Skipped, at_ms: i64) -> Result<()> {
    let (first, through) = (sql_int(skipped.first)?, sql_int(skipped.through)?);
    let reason = skipped.reason.as_str();
    let stored: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_transcript_skipped WHERE session_id=? AND worker_epoch=?
             AND first_seq<=? AND through_seq>=?)",
        params![session_id, skipped.worker_epoch, first, through],
        |row| row.get(0),
    )?;
    if stored {
        return Ok(());
    }
    let extended = tx.execute(
        "UPDATE core_transcript_skipped SET through_seq=?,recorded_at_ms=?
         WHERE session_id=? AND worker_epoch=? AND through_seq=? AND reason=?",
        params![
            through,
            at_ms,
            session_id,
            skipped.worker_epoch,
            first - 1,
            reason
        ],
    )?;
    if extended == 0 {
        tx.execute(
            "INSERT INTO core_transcript_skipped VALUES(?,?,?,?,?,?)",
            params![
                session_id,
                skipped.worker_epoch,
                first,
                through,
                reason,
                at_ms
            ],
        )?;
    }
    Ok(())
}

/// The worker events that the session's transcript passed without storing
/// them, and why.
pub fn skipped(db: &Connection, session_id: &str) -> Result<Vec<Skipped>> {
    let mut query = db.prepare_cached(
        "SELECT worker_epoch,first_seq,through_seq,reason FROM core_transcript_skipped
         WHERE session_id=? ORDER BY recorded_at_ms,worker_epoch,first_seq",
    )?;
    let mut rows = query.query([session_id])?;
    let mut skipped = Vec::new();
    while let Some(row) = rows.next()? {
        skipped.push(Skipped {
            worker_epoch: row.get(0)?,
            first: seq(row.get(1)?)?,
            through: seq(row.get(2)?)?,
            reason: SkipReason::parse(row.get_ref(3)?.as_str()?).context("unknown skip reason")?,
        });
    }
    Ok(skipped)
}

fn apply_decision(
    tx: &Tx<'_>,
    session_id: &str,
    decision: &NewDecision,
    object: Option<ObjectRef>,
    at_ms: i64,
) -> Result<()> {
    let inline = match &object {
        Some(_) => None,
        None => Some(serde_json::to_string(&decision.kind)?),
    };
    let added = tx
        .prepare_cached(
            "INSERT INTO core_transcript_inbox(session_id,source,row_seq,decision,object,
                 created_at_ms)
             VALUES(?,?,?,?,?,?) ON CONFLICT(session_id,source) DO NOTHING",
        )?
        .execute(params![
            session_id,
            decision.source,
            sql_int(decision.row_seq)?,
            inline,
            object.as_ref().map(ObjectRef::digest),
            at_ms
        ])?;
    if added == 0 {
        return Ok(());
    }
    if let Some(object) = object {
        tx.hold(&decision_holder(session_id, &decision.source), object)?;
    }
    if let DecisionKind::PromptUndelivered { content, .. } = &decision.kind {
        for name in images_in(content) {
            tx.prepare_cached("INSERT INTO core_transcript_inbox_images VALUES(?,?,?)")?
                .execute(params![session_id, decision.source, name])?;
        }
    }
    Ok(())
}

fn apply_ops(tx: &Tx<'_>, session_id: &str, ops: &[AppliedOp]) -> Result<()> {
    if ops.is_empty() {
        return Ok(());
    }
    for op in ops {
        tx.prepare_cached(
            "INSERT INTO core_transcript_ops(session_id,op_id,seq) VALUES(?,?,?)
             ON CONFLICT(session_id,op_id) DO NOTHING",
        )?
        .execute(params![session_id, op.op_id, sql_int(op.seq)?])?;
    }
    // No writer looks further back. This commit's own operations stay, or a
    // repeated commit would add them again as new ones.
    tx.prepare_cached(
        "DELETE FROM core_transcript_ops WHERE session_id=?1 AND id<=
             (SELECT id FROM core_transcript_ops WHERE session_id=?1
              ORDER BY id DESC LIMIT 1 OFFSET ?2)",
    )?
    .execute(params![session_id, i64::try_from(RECENT_OPS + ops.len())?])?;
    Ok(())
}

fn apply_row(
    tx: &Tx<'_>,
    session_id: &str,
    row: &RowWrite,
    object: Option<ObjectRef>,
    limits: &Limits,
    at_ms: i64,
) -> Result<()> {
    let at = sql_int(row.seq)?;
    let open = row.open.map(open_name);
    let payload = row.payload.as_ref().map(serde_json::Value::to_string);
    // Whether the inline content is the same, and the Object.
    let old: Option<(Option<bool>, Option<String>)> = tx
        .prepare_cached(
            "SELECT payload=?,object FROM core_transcript_rows WHERE session_id=? AND seq=?",
        )?
        .query_row(params![payload, session_id, at], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    if old.is_none() && at < limits.cleared {
        // A repeated commit: its clear already deleted the row.
        return Ok(());
    }
    let (Some(payload), Some(content)) = (payload, &row.payload) else {
        ensure!(old.is_some(), "the row to close is not stored");
        tx.prepare_cached(
            "UPDATE core_transcript_rows SET open_kind=?,updated_at_ms=?
             WHERE session_id=? AND seq=?",
        )?
        .execute(params![open, at_ms, session_id, at])?;
        return Ok(());
    };
    let digest = object.as_ref().map(|object| object.digest().to_owned());
    let existed = old.is_some();
    let (same_text, old_object) = old.unwrap_or_default();
    let same_object = old_object.is_some() && old_object == digest;
    ensure!(
        at >= limits.frozen || same_text == Some(true) || same_object,
        "the row belongs to a frozen fork prefix"
    );
    if !same_object {
        let holder = row_holder(session_id, at);
        if old_object.is_some() {
            tx.release(&holder)?;
        }
        if let Some(object) = object {
            tx.hold(&holder, object)?;
        }
    }
    let labels = Labels::of(content);
    let consumed = row.consumed.as_ref();
    let first = consumed.map(|range| sql_int(range.first)).transpose()?;
    let last = consumed.map(|range| sql_int(range.last)).transpose()?;
    tx.prepare_cached(
        "INSERT INTO core_transcript_rows(session_id,seq,open_kind,anchor_key,worker_epoch,
             first_runtime_seq,last_runtime_seq,payload,object,created_at_ms,updated_at_ms,
             event_kind,update_kind,cmid)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,?11,?12,?13)
         ON CONFLICT(session_id,seq) DO UPDATE SET
         open_kind=excluded.open_kind,anchor_key=excluded.anchor_key,payload=excluded.payload,
         object=excluded.object,event_kind=excluded.event_kind,
         update_kind=excluded.update_kind,cmid=excluded.cmid,
         first_runtime_seq=CASE
             WHEN excluded.worker_epoch IS NULL THEN first_runtime_seq
             WHEN worker_epoch IS excluded.worker_epoch
                 THEN min(first_runtime_seq,excluded.first_runtime_seq)
             ELSE excluded.first_runtime_seq END,
         last_runtime_seq=coalesce(excluded.last_runtime_seq,last_runtime_seq),
         worker_epoch=coalesce(excluded.worker_epoch,worker_epoch),
         updated_at_ms=excluded.updated_at_ms",
    )?
    .execute(params![
        session_id,
        at,
        open,
        row.anchor_key,
        consumed.map(|range| &range.worker_epoch),
        first,
        last,
        digest.is_none().then_some(payload),
        digest,
        at_ms,
        labels.event,
        labels.update,
        labels.cmid
    ])?;
    if existed {
        tx.prepare_cached("DELETE FROM core_transcript_images WHERE session_id=? AND seq=?")?
            .execute(params![session_id, at])?;
    }
    keep_images(tx, session_id, at, content)
}

fn images_in(content: &[serde_json::Value]) -> HashSet<String> {
    let mut names = HashSet::new();
    for value in content {
        collect_references(value, &mut names);
    }
    names
}

/// Record which images a row names, so that the collector keeps them.
pub(super) fn keep_images(
    tx: &Tx<'_>,
    session_id: &str,
    seq: i64,
    content: &serde_json::Value,
) -> Result<()> {
    for name in images_in(std::slice::from_ref(content)) {
        tx.prepare_cached("INSERT INTO core_transcript_images VALUES(?,?,?)")?
            .execute(params![session_id, seq, name])?;
    }
    Ok(())
}

/// Delete the rows of a session that nobody reads: not the session itself, as
/// they are cleared or it is deleted, and no fork. A deleted session goes with
/// its last fork, and then gives up the rows that it read as a fork itself.
pub(super) fn reclaim(tx: &Tx<'_>, session_id: &str) -> Result<()> {
    let mut sessions = vec![session_id.to_owned()];
    while let Some(id) = sessions.pop() {
        let limit: Option<i64> = tx
            .query_row(
                "SELECT iif(deleted_at_ms IS NULL,cleared_before,9223372036854775807)
                 FROM core_transcript_sessions WHERE session_id=?",
                [&id],
                |row| row.get(0),
            )
            .optional()?;
        let objects: Vec<(i64, bool)> = tx
            .prepare_cached(
                "DELETE FROM core_transcript_rows AS r WHERE session_id=? AND seq<?
                 AND NOT EXISTS(SELECT 1 FROM core_transcript_forks f
                     WHERE f.session_id=r.session_id AND r.seq>=f.from_seq AND r.seq<f.before_seq)
                 RETURNING seq,object IS NOT NULL",
            )?
            .query_map(params![id, limit], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (seq, _) in objects.into_iter().filter(|(_, object)| *object) {
            tx.release(&row_holder(&id, seq))?;
        }
        let gone: bool = tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM core_transcript_sessions
                 WHERE session_id=?1 AND deleted_at_ms IS NULL)
             AND NOT EXISTS(SELECT 1 FROM core_transcript_forks WHERE session_id=?1)",
            [&id],
            |row| row.get(0),
        )?;
        if gone {
            tx.execute(
                "DELETE FROM core_transcript_sessions WHERE session_id=?",
                [&id],
            )?;
            let parents = tx
                .prepare_cached(
                    "DELETE FROM core_transcript_forks WHERE fork_id=? RETURNING session_id",
                )?
                .query_map([&id], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            sessions.extend(parents);
        }
    }
    Ok(())
}

/// Stored content, from its inline column `payload` and, after it, `object`.
fn content(cas: &LocalCas, row: &rusqlite::Row<'_>, payload: usize) -> Result<serde_json::Value> {
    Ok(match row.get_ref(payload)?.as_str_or_null()? {
        Some(payload) => serde_json::from_str(payload)?,
        None => serde_json::from_slice(&cas.read(row.get_ref(payload + 1)?.as_str()?)?)?,
    })
}

/// The state a writer resumes from.
pub fn load(db: &Connection, cas: &LocalCas, session_id: &str) -> Result<Option<StoredSession>> {
    let stored: Option<(i64, i64, i64, String, bool, bool)> = db
        .query_row(
            "SELECT next_seq,freeze_floor,cleared_before,projection,importing,
                 deleted_at_ms IS NOT NULL
             FROM core_transcript_sessions WHERE session_id=?",
            [session_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((next_seq, freeze_floor, cleared_before, projection, importing, deleted)) = stored
    else {
        return Ok(None);
    };
    ensure!(!deleted, "the session {session_id} is deleted");
    ensure!(!importing, "the Hub keeps the transcript of {session_id}");
    let mut stored = StoredSession {
        next_seq: seq(next_seq)?,
        freeze_floor: seq(freeze_floor)?,
        cleared_before: seq(cleared_before)?,
        projection: serde_json::from_str(&projection).context("projection state")?,
        ..StoredSession::default()
    };
    let mut open = db.prepare_cached(
        "SELECT seq,open_kind,payload,object FROM core_transcript_rows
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
            payload: content(cas, row, 2)?,
        });
    }
    // SQLite takes the other columns from the row that has the maximum.
    let mut anchors = db.prepare_cached(
        "SELECT anchor_key,max(seq),payload,object FROM core_transcript_rows
         WHERE session_id=?1 AND anchor_key IS NOT NULL AND seq>=
             (SELECT cleared_before FROM core_transcript_sessions WHERE session_id=?1)
         GROUP BY anchor_key",
    )?;
    let mut rows = anchors.query([session_id])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let snapshot = if key.starts_with(SUBAGENT_PREFIX) {
            Some(mark_of(&content(cas, row, 2)?["update"]))
        } else {
            None
        };
        stored.anchors.push(StoredAnchor {
            key,
            seq: seq(row.get(1)?)?,
            snapshot,
        });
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

/// The newest `limit` rows in `range` that `reader` may see, newest first.
pub fn page(
    db: &Connection,
    session_id: &str,
    reader: Reader<'_>,
    range: Range<u64>,
    limit: u32,
) -> Result<Vec<PageRow>> {
    let visible: Option<(i64, i64)> = match reader {
        Reader::Session => db
            .query_row(
                "SELECT cleared_before,next_seq FROM core_transcript_sessions
                 WHERE session_id=? AND deleted_at_ms IS NULL AND NOT importing",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?,
        Reader::Fork(fork) => db
            .query_row(
                "SELECT from_seq,before_seq FROM core_transcript_forks
                 WHERE session_id=? AND fork_id=?",
                [session_id, fork],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?,
    };
    let Some((from, before)) = visible else {
        bail!("no transcript of {session_id} for this reader");
    };
    let mut query = db.prepare_cached(
        "SELECT seq,payload,object FROM core_transcript_rows
         WHERE session_id=? AND seq>=? AND seq<? ORDER BY seq DESC LIMIT ?",
    )?;
    let mut rows = query.query(params![
        session_id,
        from.max(sql_int(range.start)?),
        before.min(i64::try_from(range.end).unwrap_or(i64::MAX)),
        limit
    ])?;
    let mut page = Vec::new();
    while let Some(row) = rows.next()? {
        page.push(PageRow {
            seq: seq(row.get(0)?)?,
            body: match row.get_ref(1)?.as_str_or_null()? {
                Some(payload) => Body::Inline(serde_json::from_str(payload)?),
                None => Body::Object(row.get(2)?),
            },
        });
    }
    Ok(page)
}

/// The fork no longer reads any row of `session_id`.
pub fn release_fork(tx: &Tx<'_>, session_id: &str, fork_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM core_transcript_forks WHERE session_id=? AND fork_id=?",
        [session_id, fork_id],
    )?;
    reclaim(tx, session_id)
}

/// Everything about a session's worker events and operations. Without it a
/// repeated one is new.
pub(super) fn forget_progress(tx: &Tx<'_>, session_id: &str) -> Result<()> {
    forget_decisions(tx, "session_id=?", [session_id])?;
    for table in ["positions", "skipped", "ops"] {
        tx.execute(
            &format!("DELETE FROM core_transcript_{table} WHERE session_id=?"),
            [session_id],
        )?;
    }
    Ok(())
}

/// Delete at most `limit` rows of a deleted session that no fork reads. `true`
/// when none is left.
pub(super) fn drop_unread(tx: &Tx<'_>, session_id: &str, limit: i64) -> Result<bool> {
    let rows: Vec<(i64, bool)> = tx
        .prepare_cached(
            "DELETE FROM core_transcript_rows WHERE session_id=?1 AND seq IN (
                 SELECT seq FROM core_transcript_rows r
                 JOIN core_transcript_sessions s USING(session_id)
                 WHERE session_id=?1 AND s.deleted_at_ms IS NOT NULL
                 AND NOT EXISTS(SELECT 1 FROM core_transcript_forks f
                     WHERE f.session_id=?1 AND r.seq>=f.from_seq AND r.seq<f.before_seq)
                 ORDER BY seq LIMIT ?2)
             RETURNING seq,object IS NOT NULL",
        )?
        .query_map(params![session_id, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    for (seq, _) in rows.iter().filter(|(_, object)| *object) {
        tx.release(&row_holder(session_id, *seq))?;
    }
    Ok(i64::try_from(rows.len())? < limit)
}

/// Delete at most `limit` rows that an unfinished import copied, and the import
/// with the last one. `true` when nothing is left. Unlike [`delete`] it leaves
/// the rows that the session reads as a fork, because the session goes on.
pub(super) fn drop_import(tx: &Tx<'_>, session_id: &str, limit: i64) -> Result<bool> {
    let rows: Vec<(i64, bool)> = tx
        .prepare_cached(
            "DELETE FROM core_transcript_rows WHERE session_id=?1 AND seq IN (
                 SELECT seq FROM core_transcript_rows r
                 JOIN core_transcript_sessions s USING(session_id)
                 WHERE session_id=?1 AND importing ORDER BY seq LIMIT ?2)
             RETURNING seq,object IS NOT NULL",
        )?
        .query_map(params![session_id, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    for (seq, _) in rows.iter().filter(|(_, object)| *object) {
        tx.release(&row_holder(session_id, *seq))?;
    }
    if i64::try_from(rows.len())? == limit {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM core_transcript_sessions WHERE session_id=? AND importing",
        [session_id],
    )?;
    Ok(true)
}

/// Delete a session's transcript with its positions and inbox. Rows that a
/// fork reads stay until the last such fork gives them up or is deleted.
/// Take the session out of the writer first: a later commit would start it
/// again.
pub fn delete(tx: &Tx<'_>, session_id: &str, at_ms: i64) -> Result<()> {
    forget_progress(tx, session_id)?;
    tx.execute(
        "UPDATE core_transcript_sessions SET deleted_at_ms=?2
         WHERE session_id=?1 AND deleted_at_ms IS NULL",
        params![session_id, at_ms],
    )?;
    reclaim(tx, session_id)
}

/// Forget the positions of worker epochs that are over. `reported` names the
/// epochs that the session's Machine still has, also crashed ones that keep
/// output; ask a connected Machine, because absence is no proof while it is
/// away. An epoch that comes back anyway would store its output twice, so
/// `before_ms` adds time for a late connection.
pub fn retire_epochs(
    tx: &Tx<'_>,
    session_id: &str,
    reported: &BTreeSet<String>,
    before_ms: i64,
) -> Result<usize> {
    let idle: Vec<String> = tx
        .prepare_cached(
            "SELECT worker_epoch FROM core_transcript_positions
             WHERE session_id=? AND updated_at_ms<?",
        )?
        .query_map(params![session_id, before_ms], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut retired = 0;
    for epoch in idle.iter().filter(|epoch| !reported.contains(*epoch)) {
        retired += tx.execute(
            "DELETE FROM core_transcript_positions WHERE session_id=? AND worker_epoch=?",
            [session_id, epoch],
        )?;
    }
    Ok(retired)
}

/// The decisions `owner` has not consumed, in commit order after `after`.
pub fn pending(
    db: &Connection,
    cas: &LocalCas,
    owner: Owner,
    after: i64,
    limit: u32,
) -> Result<Vec<Decision>> {
    let mut query = db.prepare_cached(
        "SELECT id,i.session_id,source,row_seq,decision,object,created_at_ms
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
            kind: serde_json::from_value(content(cas, row, 4)?)?,
            created_at_ms: row.get(6)?,
        });
    }
    Ok(decisions)
}

/// Mark a decision consumed by `owner`. Only [`Consumption::First`] may act,
/// and its effects belong in this same transaction.
pub fn consume(tx: &Tx<'_>, id: i64, owner: Owner, at_ms: i64) -> Result<Consumption> {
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
pub fn transfer(tx: &Tx<'_>, session_id: &str, from: Owner, to: Owner) -> Result<bool> {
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

/// Forget at most `limit` decisions that were consumed longer ago than
/// [`CONSUMED_RETENTION_MS`]. Returns how many; call again while it is `limit`.
pub fn prune_consumed(tx: &Tx<'_>, now_ms: i64, limit: u32) -> Result<usize> {
    forget_decisions(
        tx,
        "id IN (SELECT id FROM core_transcript_inbox WHERE consumed_at_ms<? LIMIT ?)",
        params![now_ms - CONSUMED_RETENTION_MS, limit],
    )
}

/// Delete the decisions `which` selects, with their Objects.
fn forget_decisions(tx: &Tx<'_>, which: &str, params: impl rusqlite::Params) -> Result<usize> {
    let gone: Vec<(String, String, bool)> = tx
        .prepare_cached(&format!(
            "DELETE FROM core_transcript_inbox WHERE {which}
             RETURNING session_id,source,object IS NOT NULL"
        ))?
        .query_map(params, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (session_id, source, _) in gone.iter().filter(|(_, _, object)| *object) {
        tx.release(&decision_holder(session_id, source))?;
    }
    Ok(gone.len())
}
