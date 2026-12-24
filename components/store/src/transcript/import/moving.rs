//! A move while the Controller serves the session.
//!
//! Everything that takes long happens before the session's gate is taken. The
//! Store notes meanwhile which old rows its writers change
//! ([`crate::store::transcript_watch`]), so under the gate only those and the
//! new ones are left.

use std::collections::BTreeSet;

use super::*;
use crate::store::transcript_watch::Watch;

/// Rows that are read again at a time.
const AGAIN: usize = 64;
/// How long the session waits for the commit that moves it.
pub(super) const ANSWER: Duration = Duration::from_secs(10);

/// A session whose rows were copied and compared, and that the Hub still
/// keeps. Dropped, it leaves a copy that counts for nothing.
pub struct Moving {
    gate: Gate,
    store: Store,
    ledger: Ledger,
    session_id: String,
    watch: Watch,
    /// As it was at the last look.
    head: TranscriptHead,
    copied: Copied,
    /// Rows below the end that have to be copied again.
    again: BTreeSet<u64>,
    /// After the last copied row.
    projection: ProjectionState,
}

/// The session did not move.
#[derive(Debug)]
pub enum Unsealed {
    /// The Hub keeps the session, and nothing of it changed.
    Kept(anyhow::Error),
    /// The commit may have happened. Only the ledger can tell, and it does not
    /// answer. Until it does nobody may write to the session.
    Unknown(anyhow::Error),
}

impl std::fmt::Display for Unsealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Kept(error) => write!(f, "{error:#}"),
            Self::Unknown(error) => write!(f, "the outcome of the move is unknown: {error:#}"),
        }
    }
}

impl std::error::Error for Unsealed {}

impl From<anyhow::Error> for Unsealed {
    fn from(error: anyhow::Error) -> Self {
        Self::Kept(error)
    }
}

pub(super) async fn read<T: Send + 'static>(
    ledger: &Ledger,
    work: impl FnOnce(&Connection, &LocalCas) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = ledger.clone();
    tokio::task::spawn_blocking(move || ledger.read(|db| work(db, ledger.cas()))).await?
}

pub(super) async fn asks_moved(ledger: &Ledger, session_id: &str) -> Result<bool> {
    let id = session_id.to_owned();
    read(ledger, move |db, _| is_moved(db, &id)).await
}

async fn head(store: &Store, session_id: &str) -> Result<TranscriptHead> {
    let head = store.transcript_head(session_id).await?;
    head.context("no such session")
}

/// Whether the rows are within what is `left`.
pub(super) fn fits(rows: &[OldRow], left: &mut usize) -> bool {
    let bytes = rows.iter().map(|row| row.payload.len()).sum();
    let fits = left.checked_sub(bytes);
    *left = fits.unwrap_or(0);
    fits.is_some()
}

fn event_of(row: &OldRow) -> Result<Event> {
    let content = serde_json::from_str(&row.payload)
        .with_context(|| format!("content of row {}", row.seq))?;
    event(row.seq, content)
}

/// The sequences whose row the ledger lacks or holds with other content.
fn differing(
    db: &Connection,
    cas: &LocalCas,
    session_id: &str,
    rows: &[OldRow],
) -> Result<Vec<u64>> {
    let mut query = db.prepare_cached(
        "SELECT created_at_ms,payload,object FROM core_transcript_rows
         WHERE session_id=? AND seq=?",
    )?;
    let mut differ = Vec::new();
    for row in rows {
        let mut stored = query.query(params![session_id, sql_int(row.seq)?])?;
        let same = match stored.next()? {
            None => false,
            Some(held) => {
                let content = match held.get_ref(1)?.as_str_or_null()? {
                    Some(payload) => payload == row.payload,
                    None => cas.read(held.get_ref(2)?.as_str()?)? == row.payload.as_bytes(),
                };
                content && held.get::<_, i64>(0)? == row.at_ms
            }
        };
        if !same {
            differ.push(row.seq);
        }
    }
    Ok(differ)
}

impl Moving {
    /// Copy the transcript and compare both sides, without any gate and while
    /// the Hub goes on. `None` when the session has moved. On
    /// [`crate::actor_ledger::LedgerBusy`] or a paused ledger try again later;
    /// what was copied is not copied twice.
    pub async fn begin(
        gate: &Gate,
        store: &Store,
        ledger: &Ledger,
        session_id: &str,
    ) -> Result<Option<Self>> {
        gate.check()?;
        if asks_moved(ledger, session_id).await? {
            return Ok(None);
        }
        gate.check_providers(&head(store, session_id).await?.providers)?;
        // Before the ledger names the first image.
        store.expect_ledger_images().await?;
        Self::of(gate, store, ledger, session_id).await.map(Some)
    }

    pub(super) async fn of(
        gate: &Gate,
        store: &Store,
        ledger: &Ledger,
        session_id: &str,
    ) -> Result<Self> {
        let watch = store.watch_transcript(session_id)?;
        let head = head(store, session_id).await?;
        let copied = copy_rows(gate, store, ledger, session_id, &head).await?;
        let mut moving = Self {
            gate: gate.clone(),
            store: store.clone(),
            ledger: ledger.clone(),
            session_id: session_id.to_owned(),
            watch,
            head,
            copied,
            again: BTreeSet::new(),
            projection: ProjectionState::default(),
        };
        moving.compare().await?;
        Ok(moving)
    }

    /// Read every row again on both sides. One that differs was changed
    /// meanwhile, and is copied again.
    async fn compare(&mut self) -> Result<()> {
        let mut from = 0;
        while from < self.copied.end {
            let began = Instant::now();
            let mut rows = self
                .store
                .transcript_rows(&self.session_id, from, STEP_BYTES)
                .await?;
            let Some(last) = rows.last() else {
                break;
            };
            from = last.seq + 1;
            rows.retain(|row| row.seq < self.copied.end);
            let id = self.session_id.clone();
            let mut projection = std::mem::take(&mut self.projection);
            let work = move |db: &Connection, cas: &LocalCas| {
                let differ = differing(db, cas, &id, &rows)?;
                for row in &rows {
                    projection.applied(&event_of(row)?, true);
                }
                Ok((projection, differ))
            };
            let (projection, differ) = read(&self.ledger, work).await?;
            self.projection = projection;
            self.again.extend(differ);
            self.gate.pace.rest(began).await?;
        }
        Ok(())
    }

    /// Take over what the Hub wrote since the last look. `false` when that is
    /// more than about `limit` bytes: then a part is still left. Without the
    /// gate there can be more right after it.
    ///
    /// # Errors
    /// When old rows are gone or cannot be stored. Begin anew then.
    pub async fn catch_up(&mut self, limit: Option<usize>) -> Result<bool> {
        let changed = self.watch.take();
        ensure!(
            !changed.all,
            "the old transcript was cleared or rebuilt during the move"
        );
        let head = head(&self.store, &self.session_id).await?;
        ensure!(!head.forking, "a fork of the session is being made");
        ensure!(!head.advancing, "the session is changing its agent");
        // An anchor that went to another row leaves both changed.
        let sides = [(&self.head, &head), (&head, &self.head)];
        let moved = sides.into_iter().flat_map(|(one, other)| {
            let differs = |(key, seq): &(&String, &u64)| other.anchors.get(*key) != Some(*seq);
            one.anchors.iter().filter(differs).map(|(_, seq)| *seq)
        });
        let end = self.copied.end;
        let changed = changed.rows.into_iter().chain(moved);
        self.again.extend(changed.filter(|seq| *seq < end));
        self.head = head;
        let mut left = limit.unwrap_or(usize::MAX);
        let at_once = limit.is_some();
        Ok(self.copy_again(&mut left, at_once).await? && self.copy_new(&mut left, at_once).await?)
    }

    async fn copy_again(&mut self, left: &mut usize, at_once: bool) -> Result<bool> {
        while !self.again.is_empty() {
            let again: Vec<_> = self.again.iter().copied().take(AGAIN).collect();
            let rows = self
                .store
                .transcript_rows_at(&self.session_id, &again)
                .await?;
            if !fits(&rows, left) {
                return Ok(false);
            }
            // A write that ended after the copy began is noted, and copied too.
            let (id, old) = (self.session_id.clone(), rows.clone());
            let work = move |db: &Connection, cas: &LocalCas| differing(db, cas, &id, &old);
            let differ = read(&self.ledger, work).await?;
            for row in rows.iter().filter(|row| differ.contains(&row.seq)) {
                // The projection goes on from the others, which never change.
                ensure!(
                    matches!(event_of(row)?, Event::Update { .. }),
                    "row {} was changed during the move",
                    row.seq
                );
            }
            // The anchor of an old repair names no row.
            self.store_rows(rows, at_once).await?;
            for seq in again {
                self.again.remove(&seq);
            }
        }
        Ok(true)
    }

    async fn copy_new(&mut self, left: &mut usize, at_once: bool) -> Result<bool> {
        loop {
            let bytes = STEP_BYTES.min(left.saturating_add(1));
            let rows = self
                .store
                .transcript_rows(&self.session_id, self.copied.end, bytes)
                .await?;
            let Some(last) = rows.last() else {
                return Ok(true);
            };
            if !fits(&rows, left) {
                return Ok(false);
            }
            let end = last.seq + 1;
            let events: Vec<_> = rows.iter().map(event_of).collect::<Result<_>>()?;
            self.store_rows(rows, at_once).await?;
            for event in &events {
                self.projection.applied(event, true);
            }
            self.copied.rows += u64::try_from(events.len())?;
            self.copied.end = end;
        }
    }

    /// Store rows, and compare them with what the ledger has then.
    async fn store_rows(&mut self, rows: Vec<OldRow>, at_once: bool) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let written = u64::try_from(rows.len())?;
        let step = Step::of(rows.clone(), &self.head.anchors)?;
        let cas = self.ledger.cas().clone();
        let stage = move || Changes::stage(&cas, step.0, Vec::new());
        let changes = tokio::task::spawn_blocking(stage).await??;
        let class = if at_once {
            WriteClass::Command
        } else {
            WriteClass::Background {
                bytes: changes.bytes(),
            }
        };
        let id = self.session_id.clone();
        let write = move |tx: &Tx<'_>| changes.apply(tx, &id);
        self.ledger.core(class, write).await?;
        let id = self.session_id.clone();
        let work = move |db: &Connection, cas: &LocalCas| differing(db, cas, &id, &rows);
        let differ = read(&self.ledger, work).await?;
        ensure!(
            differ.is_empty(),
            "the copy differs from the old transcript in the rows {differ:?}"
        );
        self.copied.written += written;
        Ok(())
    }

    /// Move the session, under its gate and right after a [`Self::catch_up`]
    /// with the Hub's write queue empty and nothing running.
    ///
    /// # Errors
    /// Says whether the Hub still keeps the session.
    pub async fn seal(self, handover: Handover, at_ms: i64) -> Result<Copied, Unsealed> {
        let (store, id) = (self.store.clone(), self.session_id.clone());
        let copied = self.seal_marked(handover, at_ms, true).await?;
        // The ledger has decided. Without this the mark only says less.
        if let Err(error) = store.mark_transcript(&id, true).await {
            tracing::warn!(
                session_id = id,
                error = format!("{error:#}"),
                "moved transcript keeps its first mark"
            );
        }
        Ok(copied)
    }

    async fn check(&self) -> Result<()> {
        self.gate.check()?;
        ensure!(
            self.copied.end <= self.head.next_seq,
            "a row has a sequence that was never given out"
        );
        let id = self.session_id.clone();
        let count = move |db: &Connection, _: &LocalCas| {
            let sql = "SELECT count(*) FROM core_transcript_rows WHERE session_id=?";
            Ok(db.query_row(sql, [&id], |row| row.get::<_, i64>(0))?)
        };
        let copies = u64::try_from(read(&self.ledger, count).await?)?;
        let rows = self.store.transcript_row_count(&self.session_id).await?;
        ensure!(
            (rows, copies) == (self.copied.rows, self.copied.rows),
            "there are {rows} old rows and {copies} copies, and {} were compared",
            self.copied.rows
        );
        // Last, so that it is as new as it can be.
        let head = head(&self.store, &self.session_id).await?;
        let changed = self.watch.take();
        ensure!(
            head == self.head && changed.rows.is_empty() && !changed.all && self.again.is_empty(),
            "the old transcript changed during the move"
        );
        Ok(())
    }

    /// [`Self::seal`]. Without `mark` it writes nothing to the Store.
    pub(super) async fn seal_marked(
        self,
        handover: Handover,
        at_ms: i64,
        mark: bool,
    ) -> Result<Copied, Unsealed> {
        self.check().await?;
        let Self {
            gate,
            store,
            ledger,
            session_id,
            head,
            copied,
            projection,
            ..
        } = self;
        let commit = moving_commit(&session_id, head, projection, handover);
        let seal = move |tx: &Tx<'_>| {
            // From this commit on no release may run that cannot read it.
            ledger_format::mark_as(tx, &gate.floor, TRANSCRIPTS, gate.writes)?;
            let moved = tx.execute(
                "UPDATE core_transcript_sessions SET importing=0
                 WHERE session_id=? AND importing AND deleted_at_ms IS NULL",
                [&commit.session_id],
            )?;
            ensure!(moved == 1, "no import of this session is in progress");
            sqlite::apply_session(tx, &commit, &mut sqlite::Staged::default(), at_ms)
        };
        if mark {
            // No reader may take the old rows for the transcript from the commit on.
            if let Err(error) = store.mark_transcript(&session_id, false).await {
                // It may be there all the same.
                store.unmark_transcript(&session_id).await?;
                return Err(Unsealed::Kept(error));
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        crate::store::fixtures::SqliteWriteLatch::pause("transcript::marked").await;
        let sealed = ledger.core(WriteClass::Command, seal);
        let error = match tokio::time::timeout(ANSWER, sealed).await {
            Ok(Ok(())) => {
                #[cfg(any(test, feature = "test-support"))]
                crate::store::fixtures::SqliteWriteLatch::pause("transcript::sealed").await;
                return Ok(copied);
            }
            Ok(Err(error)) => error,
            // It can still commit, whatever the ledger says now.
            Err(late) => return Err(Unsealed::Unknown(late.into())),
        };
        match asks_moved(&ledger, &session_id).await {
            // Only the reply was lost.
            Ok(true) => Ok(copied),
            Ok(false) => {
                if mark {
                    store.unmark_transcript(&session_id).await?;
                }
                Err(Unsealed::Kept(error))
            }
            // The mark stays, and asks later.
            Err(silent) => Err(Unsealed::Unknown(error.context(format!("{silent:#}")))),
        }
    }
}
