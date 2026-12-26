//! Taking over the transcript of a session that the Hub kept in its Store.
//!
//! [`Moving::begin`] copies the old rows and compares both sides while the Hub
//! goes on writing. Under the session's advance gate only the rows since then
//! are left ([`Moving::catch_up`]), and [`Moving::seal`] records the move. That
//! one commit decides: before it the Hub keeps the transcript, and
//! what was copied counts for nothing ([`super::sqlite::delete`] drops it).
//! After it only the writer stores and acknowledges the session's output.
//!
//! The old rows are only read, and stay. An import raises no decisions: the
//! Hub took them when the rows were written.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _, params};
use sha2::{Digest as _, Sha256};

use super::position::{Position, SkipReason, Skipped};
use super::projection::ProjectionState;
use super::record::{ForkHold, RowWrite, SessionCommit};
use super::sqlite::{self, TranscriptTables, seq, sql_int};
use crate::actor_ledger::{CoreTx, Ledger, LocalCas, ObjectRef, WriteClass};
use crate::agent_model::Event;
use crate::ledger_format::{self, TRANSCRIPTS};
use crate::persistence::blocks::OpenKind;
use crate::persistence::take_persisted_cmid;
use crate::store::Store;
use crate::store::transcript_source::{MOVABLE, OldRow, TranscriptHead, staying};
use crate::transcript_anchors::anchor_key;

mod moving;
mod returning;
pub use moving::{Moving, Unsealed};
pub use returning::{Returned, Returning, copies, drop_copy};

/// How much of the old rows one step reads, compares and writes.
const STEP_BYTES: usize = 1024 * 1024;

type Tx<'a> = CoreTx<'a, TranscriptTables>;

/// Leaves the databases to everybody else between two steps of a copy, and can
/// end it there.
#[derive(Debug, Clone, Default)]
pub struct Pace {
    stop: Arc<AtomicBool>,
    rests: bool,
}

/// Somebody stopped the copy. Nothing moved.
#[derive(Debug, PartialEq, Eq)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the copy was stopped")
    }
}

impl std::error::Error for Stopped {}

impl Pace {
    /// After each step rest as long as it took.
    #[must_use]
    pub fn resting() -> Self {
        Self {
            rests: true,
            ..Self::default()
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    async fn rest(&self, began: Instant) -> Result<(), Stopped> {
        if self.stopped() {
            return Err(Stopped);
        }
        if self.rests {
            tokio::time::sleep(began.elapsed().min(Duration::from_secs(1))).await;
        }
        Ok(())
    }
}

/// Whether sessions may move at all: this release has to put the format in use,
/// and the host has to refuse every release that cannot read it.
#[derive(Debug, Clone)]
pub struct Gate {
    floor: PathBuf,
    writes: &'static [u32],
    /// The Providers whose sessions may move.
    providers: &'static [&'static str],
    pace: Pace,
}

#[cfg(any(test, feature = "test-support"))]
impl crate::store::session_export::rehearsal::Candidate {
    /// Keep the ordinary reader floor and the protected-provider veto.
    #[must_use]
    pub fn transcript(self, gate: Gate) -> Gate {
        gate.moving(self.providers())
    }
}

impl Gate {
    /// `floor` is the file named by `MATRIX_LEDGER_READER_FLOOR`.
    #[must_use]
    pub fn new(floor: PathBuf) -> Self {
        Self {
            floor,
            writes: ledger_format::WRITES,
            providers: MOVABLE,
            pace: Pace::default(),
        }
    }

    /// The gate of a later release with a longer list.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn moving(self, providers: &'static [&'static str]) -> Self {
        Self { providers, ..self }
    }

    #[must_use]
    pub fn paced(self, pace: Pace) -> Self {
        Self { pace, ..self }
    }

    /// Whether a session with these Providers may move.
    #[must_use]
    pub fn admits(&self, providers: &[String]) -> bool {
        staying(providers, self.providers).is_none()
    }

    /// # Errors
    /// Names the Provider that keeps the session in the main Store.
    pub fn check_providers(&self, providers: &[String]) -> Result<()> {
        match staying(providers, self.providers) {
            None => Ok(()),
            Some(provider) => {
                bail!("transcript_stays: a session that used {provider} does not move")
            }
        }
    }

    /// # Errors
    /// Says why this release, or this host, moves nothing.
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.writes.contains(&TRANSCRIPTS),
            "this release does not move transcripts"
        );
        ensure!(
            ledger_format::reader_floor(&self.floor) >= TRANSCRIPTS,
            "rollback_release_unverified"
        );
        Ok(())
    }
}

/// What only the Hub's memory knows when the session moves.
#[derive(Debug, Clone, Default)]
pub struct Handover {
    /// The last event the Hub projected, for each worker epoch that still
    /// runs. The worker's next event follows it. Without a worker: none.
    pub positions: Vec<Position>,
    /// Rows that later events still change, such as a tool call that outlives
    /// its turn.
    pub open_rows: Vec<(u64, OpenKind)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    /// The rows there are now, in both places.
    pub rows: u64,
    /// The ones this call wrote and deleted.
    pub written: u64,
    pub deleted: u64,
    /// Over the sequence, time and content of all rows.
    pub digest: String,
    /// The sequence after the last row.
    pub end: u64,
}

/// The digest of rows in order.
#[derive(Default)]
struct RowDigest {
    rows: u64,
    hash: Sha256,
}

impl RowDigest {
    fn add(&mut self, seq: u64, at_ms: i64, payload: &[u8]) -> Result<()> {
        self.rows += 1;
        self.hash.update(seq.to_be_bytes());
        self.hash.update(at_ms.to_be_bytes());
        self.hash
            .update(u64::try_from(payload.len())?.to_be_bytes());
        self.hash.update(payload);
        Ok(())
    }

    fn finish(self) -> (u64, String) {
        (self.rows, format!("{:x}", self.hash.finalize()))
    }
}

/// Whether the ledger keeps the session's transcript, and the Hub does not.
pub fn is_moved(db: &Connection, session_id: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT NOT importing FROM core_transcript_sessions WHERE session_id=?",
            [session_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Make the ledger's rows the same as the old ones. Repeat it as you like; a
/// step that has nothing to change writes nothing. On
/// [`crate::actor_ledger::LedgerBusy`] or a paused ledger try again later.
pub async fn copy(gate: &Gate, store: &Store, ledger: &Ledger, session_id: &str) -> Result<Copied> {
    gate.check()?;
    let head = store
        .transcript_head(session_id)
        .await?
        .context("no such session")?;
    gate.check_providers(&head.providers)?;
    // Before the ledger names the first image.
    store.expect_ledger_images().await?;
    copy_rows(gate, store, ledger, session_id, &head).await
}

async fn copy_rows(
    gate: &Gate,
    store: &Store,
    ledger: &Ledger,
    session_id: &str,
    head: &TranscriptHead,
) -> Result<Copied> {
    gate.check_providers(&head.providers)?;
    let id = session_id.to_owned();
    let begin = move |tx: &Tx<'_>| begin(tx, &id);
    ledger.core(WriteClass::Command, begin).await?;
    let (mut copied, mut digest, mut from) = (Copied::default(), RowDigest::default(), 0);
    loop {
        let began = Instant::now();
        let rows = store.transcript_rows(session_id, from, STEP_BYTES).await?;
        for row in &rows {
            digest.add(row.seq, row.at_ms, row.payload.as_bytes())?;
        }
        let next = rows.last().map(|row| row.seq + 1);
        let step = Step::of(rows, &head.anchors)?;
        let (id, reader) = (session_id.to_owned(), ledger.clone());
        let changes = tokio::task::spawn_blocking(move || {
            // Large rows become files, which must not hold up the ledger's reader.
            let (rows, gone) = reader.read(|db| step.changes(db, &id, from, next))?;
            Changes::stage(reader.cas(), rows, gone)
        })
        .await??;
        copied.written += u64::try_from(changes.rows.len())?;
        copied.deleted += u64::try_from(changes.gone.len())?;
        if !changes.rows.is_empty() || !changes.gone.is_empty() {
            let bytes = changes.bytes();
            let id = session_id.to_owned();
            let write = move |tx: &Tx<'_>| changes.apply(tx, &id);
            ledger.core(WriteClass::Background { bytes }, write).await?;
        }
        let Some(next) = next else {
            break;
        };
        from = next;
        gate.pace.rest(began).await?;
    }
    copied.end = from;
    (copied.rows, copied.digest) = digest.finish();
    Ok(copied)
}

/// Read every old row as an import would, and write nothing.
///
/// # Errors
/// With the first row that no import could take over.
pub async fn check_rows(store: &Store, session_id: &str) -> Result<()> {
    let head = store
        .transcript_head(session_id)
        .await?
        .context("no such session")?;
    let mut from = 0;
    loop {
        let rows = store.transcript_rows(session_id, from, STEP_BYTES).await?;
        let Some(last) = rows.last() else {
            return Ok(());
        };
        ensure!(
            last.seq < head.next_seq,
            "a row has a sequence that was never given out"
        );
        from = last.seq + 1;
        let anchors = head.anchors.clone();
        tokio::task::spawn_blocking(move || {
            for row in Step::of(rows, &anchors)?.0 {
                event(row.old.seq, row.content)?;
            }
            anyhow::Ok(())
        })
        .await??;
    }
}

/// The event of a stored row.
fn event(seq: u64, mut content: serde_json::Value) -> Result<Event> {
    take_persisted_cmid(&mut content);
    serde_json::from_value(content).with_context(|| format!("event of row {seq}"))
}

/// Move a session at once, with nothing running and the Hub's write queue empty.
/// Returns `None` when it had moved before: a caller that lost the reply asks
/// again.
pub async fn finish(
    gate: &Gate,
    store: &Store,
    ledger: &Ledger,
    session_id: &str,
    handover: Handover,
    at_ms: i64,
) -> Result<Option<Copied>> {
    let Some(mut moving) = Moving::begin(gate, store, ledger, session_id).await? else {
        return Ok(None);
    };
    moving.catch_up(None).await?;
    Ok(Some(moving.seal(handover, at_ms).await?))
}

/// [`finish`], and write nothing to the Store.
#[cfg(test)]
pub(super) async fn finish_unmarked(
    gate: &Gate,
    store: &Store,
    ledger: &Ledger,
    session_id: &str,
    handover: Handover,
    at_ms: i64,
) -> Result<Copied> {
    let mut moving = Moving::of(gate, store, ledger, session_id).await?;
    moving.catch_up(None).await?;
    Ok(moving.seal_marked(handover, at_ms, false).await?)
}

/// Everything but the rows, as a commit of the writer would store it.
fn moving_commit(
    session_id: &str,
    head: TranscriptHead,
    projection: ProjectionState,
    handover: Handover,
) -> SessionCommit {
    let mut positions = handover.positions;
    positions.retain(|position| position.durable > 0);
    let skipped = positions
        .iter()
        .map(|position| Skipped {
            worker_epoch: position.worker_epoch.clone(),
            first: 1,
            through: position.durable,
            reason: SkipReason::Handover,
        })
        .collect();
    let rows = handover
        .open_rows
        .into_iter()
        .map(|(seq, kind)| RowWrite {
            seq,
            payload: None,
            open: Some(kind),
            anchor_key: None,
            consumed: None,
        })
        .collect();
    let forks = head.forks.into_iter().map(|(fork_id, before)| ForkHold {
        fork_id,
        from: 0,
        before,
    });
    let forks = forks.collect();
    SessionCommit {
        session_id: session_id.to_owned(),
        cleared_before: None,
        continues: None,
        next_seq: head.next_seq,
        freeze_floor: head.freeze_floor,
        projection,
        forks,
        rows,
        positions,
        skipped,
        decisions: Vec::new(),
        ops: Vec::new(),
    }
}

fn begin(tx: &Tx<'_>, session_id: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO core_transcript_sessions(session_id,importing,next_seq,projection)
         VALUES(?,1,0,'{}') ON CONFLICT DO NOTHING",
        [session_id],
    )?;
    ensure_importing(tx, session_id)
}

fn ensure_importing(tx: &Tx<'_>, session_id: &str) -> Result<()> {
    let importing: bool = tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM core_transcript_sessions
             WHERE session_id=? AND importing AND deleted_at_ms IS NULL)",
        )?
        .query_row([session_id], |row| row.get(0))?;
    ensure!(importing, "the ledger already keeps this transcript");
    Ok(())
}

/// One old row with the anchor it carries now.
struct Row {
    old: OldRow,
    content: serde_json::Value,
    anchor: Option<String>,
}

/// The old rows of one step.
struct Step(Vec<Row>);

impl Step {
    fn of(rows: Vec<OldRow>, anchors: &HashMap<String, u64>) -> Result<Self> {
        let rows = rows.into_iter().map(|old| {
            let content: serde_json::Value = serde_json::from_str(&old.payload)
                .with_context(|| format!("content of row {}", old.seq))?;
            // Rows from before the anchors were recorded can repeat a key. Only
            // the recorded one is still replaced.
            let anchor = content
                .get("update")
                .and_then(anchor_key)
                .filter(|key| anchors.get(key).is_none_or(|seq| *seq == old.seq));
            Ok(Row {
                old,
                content,
                anchor,
            })
        });
        rows.collect::<Result<_>>().map(Self)
    }

    /// The rows that the ledger lacks or holds differently, and the sequences
    /// it has too many. The step covers the sequences from `from` to `next`, or
    /// all that follow.
    fn changes(
        self,
        db: &Connection,
        session_id: &str,
        from: u64,
        next: Option<u64>,
    ) -> Result<(Vec<Row>, Vec<u64>)> {
        let mut query = db.prepare_cached(
            "SELECT seq,created_at_ms,anchor_key,payload,object FROM core_transcript_rows
             WHERE session_id=? AND seq>=? AND seq<? ORDER BY seq",
        )?;
        let end = next.map_or(Ok(i64::MAX), sql_int)?;
        let mut stored = query.query(params![session_id, sql_int(from)?, end])?;
        let (mut changed, mut gone) = (Vec::new(), Vec::new());
        let mut rows = self.0.into_iter().peekable();
        while let Some(held) = stored.next()? {
            let at = seq(held.get(0)?)?;
            while let Some(row) = rows.next_if(|row| row.old.seq < at) {
                changed.push(row);
            }
            let Some(row) = rows.next_if(|row| row.old.seq == at) else {
                gone.push(at);
                continue;
            };
            let content = &row.old.payload;
            let same_content = match held.get_ref(3)?.as_str_or_null()? {
                Some(payload) => payload == content,
                None => held.get_ref(4)?.as_str()? == crate::digest::hex_sha256(content.as_bytes()),
            };
            if !same_content
                || held.get::<_, i64>(1)? != row.old.at_ms
                || held.get_ref(2)?.as_str_or_null()? != row.anchor.as_deref()
            {
                changed.push(row);
            }
        }
        changed.extend(rows);
        Ok((changed, gone))
    }
}

struct Changes {
    rows: Vec<(Row, Option<ObjectRef>)>,
    gone: Vec<u64>,
}

impl Changes {
    fn stage(cas: &LocalCas, rows: Vec<Row>, gone: Vec<u64>) -> Result<Self> {
        let rows = rows.into_iter().map(|row| {
            let object = sqlite::is_large(row.old.payload.len(), false)
                .then(|| cas.stage(row.old.payload.as_bytes()))
                .transpose()?;
            Ok((row, object))
        });
        Ok(Self {
            rows: rows.collect::<Result<_>>()?,
            gone,
        })
    }

    fn bytes(&self) -> usize {
        let rows = self.rows.iter().map(|(row, object)| {
            let inline = object.is_none().then_some(row.old.payload.len());
            512 + inline.unwrap_or(0)
        });
        rows.sum::<usize>() + 64 * self.gone.len()
    }

    fn apply(self, tx: &Tx<'_>, session_id: &str) -> Result<()> {
        ensure_importing(tx, session_id)?;
        let old = self.rows.iter().map(|(row, _)| row.old.seq);
        for at in self.gone.iter().copied().chain(old) {
            let at = sql_int(at)?;
            tx.prepare_cached("DELETE FROM core_transcript_rows WHERE session_id=? AND seq=?")?
                .execute(params![session_id, at])?;
            tx.release(&sqlite::row_holder(session_id, at))?;
        }
        for (row, object) in self.rows {
            let at = sql_int(row.old.seq)?;
            let digest = object.as_ref().map(|object| object.digest().to_owned());
            let labels = sqlite::Labels::of(&row.content);
            if let Some(object) = object {
                tx.hold(&sqlite::row_holder(session_id, at), object)?;
            }
            tx.prepare_cached(
                "INSERT INTO core_transcript_rows(session_id,seq,anchor_key,payload,object,
                     created_at_ms,updated_at_ms,event_kind,update_kind,cmid)
                 VALUES(?1,?2,?3,?4,?5,?6,?6,?7,?8,?9)",
            )?
            .execute(params![
                session_id,
                at,
                row.anchor,
                digest.is_none().then_some(row.old.payload),
                digest,
                row.old.at_ms,
                labels.event,
                labels.update,
                labels.cmid
            ])?;
            sqlite::keep_images(tx, session_id, at, &row.content)?;
        }
        Ok(())
    }
}
