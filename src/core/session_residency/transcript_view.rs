//! A session's read side. The actor serializes publication with its reads.
//! There is no second reducer, sequence allocator or acknowledgment path here.
use super::{bounded_snapshot, session_attention};
use crate::core::{Envelope, HOT_TAIL, HOT_TAIL_MAX_BYTES, Status};
use crate::model::{bound_history_page, estimated_envelope_bytes};
use crate::store::Store;
use crate::store::transcripts::{Find, Order, Transcript};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::ops::Range;

const MAX_PENDING_ROWS: usize = 1024;
const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;

struct Revision {
    // An open block can be replaced long after its first sequence is durable.
    source: u64,
    row: Envelope,
}

struct Tail {
    status: Status,
    rows: Vec<Envelope>,
    start: bool,
}

/// Owned by one session actor for one uninterrupted period of ownership.
/// Drop it on Clear, hold, deletion or handover. Open again under the actor's
/// admission gate before accepting new rows or replay from the writer.
pub struct TranscriptView {
    store: Store,
    id: String,
    durable: Range<u64>,
    next: u64,
    pending: BTreeMap<u64, Revision>,
    bytes: usize,
    resident: Option<Tail>,
}

impl TranscriptView {
    pub async fn open(store: Store, id: &str) -> Result<Self> {
        let durable = store.transcript(id).await?.ledger_range()?;
        Ok(Self {
            store,
            id: id.to_owned(),
            next: durable.end,
            durable,
            pending: BTreeMap::new(),
            bytes: 0,
            resident: None,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.id
    }

    /// Whether a response could include a revision still held in memory.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// One numbered projection from the actor, with the reducer's whole
    /// replacement (possibly at an older key), or no history row. On refusal
    /// the owner must stop publication until it can retry or reopen.
    pub fn observe(&mut self, source: u64, canonical: Option<Envelope>) -> Result<()> {
        ensure!(source == self.next, "unexpected transcript position");
        let next = source
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("transcript exhausted"))?;
        if let Some(row) = canonical {
            ensure!(row.session_id == self.id, "foreign transcript row");
            ensure!(
                (self.durable.start..=source).contains(&row.seq),
                "invalid row position"
            );
            let previous = self.pending.get(&row.seq);
            ensure!(
                row.seq == source || row.seq < self.durable.end || previous.is_some(),
                "replacement has no live row"
            );
            let old = previous.map_or(0, |r| estimated_envelope_bytes(&r.row));
            let bytes = (self.bytes - old).saturating_add(estimated_envelope_bytes(&row));
            ensure!(
                bytes <= MAX_PENDING_BYTES
                    && (previous.is_some() || self.pending.len() < MAX_PENDING_ROWS),
                "transcript buffer full"
            );
            self.pending.insert(row.seq, Revision { source, row });
            self.bytes = bytes;
            self.resident = None;
        }
        self.next = next;
        Ok(())
    }

    /// Release covered revisions after a writer commit, including when no
    /// client reads this session. A later revision of the same key survives.
    pub async fn refresh(&mut self) -> Result<()> {
        self.pin().await?;
        Ok(())
    }

    async fn pin(&mut self) -> Result<Transcript<'static>> {
        let tx = self.store.transcript(&self.id).await?;
        let range = tx.ledger_range()?;
        ensure!(
            range.start == self.durable.start
                && (self.durable.end..=self.next).contains(&range.end),
            "transcript ownership or position changed"
        );
        if range.end > self.durable.end {
            self.pending.retain(|_, revision| {
                if revision.source < range.end {
                    self.bytes -= estimated_envelope_bytes(&revision.row);
                    false
                } else {
                    true
                }
            });
            self.durable = range;
            self.resident = None;
        }
        Ok(tx)
    }

    /// A bounded cursor page in ascending order. A short page can be caused
    /// by the byte budget. Only the explicit start flag ends a traversal.
    pub async fn history_page(
        &mut self,
        before: u64,
        limit: usize,
    ) -> Result<(Vec<Envelope>, Option<u64>, bool)> {
        ensure!((1..=HOT_TAIL).contains(&limit), "invalid history limit");
        let mut tx = self.pin().await?;
        let (rows, start) = self.newest(&mut tx, before, limit).await?;
        let count = rows.len();
        let rows = bound_history_page(rows);
        let start = start && rows.len() == count;
        let cursor = rows.first().filter(|_| !start).map(|row| row.seq);
        Ok((rows, cursor, start))
    }

    pub async fn event(&mut self, seq: u64) -> Result<Option<Envelope>> {
        let mut tx = self.pin().await?;
        if let Some(revision) = self.pending.get(&seq) {
            return Ok(Some(revision.row.clone()));
        }
        if !self.durable.contains(&seq) {
            return Ok(None);
        }
        Ok(tx.row(seq).await?.and_then(|row| tx.envelope(row)))
    }

    /// Merge newest first. Never infer a contiguous set of *row* keys from
    /// event positions. A byte-limited fetch may need another batch when an
    /// earlier, larger stored row is shadowed by a smaller live revision.
    async fn newest(
        &self,
        tx: &mut Transcript<'_>,
        before: u64,
        limit: usize,
    ) -> Result<(Vec<Envelope>, bool)> {
        let mut live = self.pending.range(..before).rev().peekable();
        let mut end = before.min(self.durable.end);
        let mut batch = Vec::new().into_iter().peekable();
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        let mut skipped_older = false;
        let start = loop {
            if batch.peek().is_none() && end > self.durable.start {
                let find = Find {
                    range: self.durable.start..end,
                    order: Order::Newest,
                    limit: limit + 1 - rows.len(),
                    bytes: HOT_TAIL_MAX_BYTES,
                    ..Find::default()
                };
                let found = tx.find(&find).await?;
                end = found.last().map_or(self.durable.start, |row| row.seq);
                batch = found.into_iter().peekable();
            }
            let stored = batch.peek().map(|row| row.seq);
            let pending = live.peek().map(|(seq, _)| **seq);
            if stored.is_none() && pending.is_none() {
                // Store history keeps a cursor if any stored row precedes the
                // oldest returned one. A page of only unknown rows ends it.
                break rows.is_empty() || !skipped_older;
            }
            if rows.len() == limit {
                break false;
            }
            let row = if pending >= stored {
                if pending == stored {
                    batch.next();
                }
                live.next().expect("live key").1.row.clone()
            } else {
                let Some(row) = tx.envelope(batch.next().expect("stored key")) else {
                    skipped_older = true;
                    continue;
                };
                row
            };
            skipped_older = false;
            bytes = bytes.saturating_add(serde_json::to_vec(&row)?.len());
            if bytes > HOT_TAIL_MAX_BYTES && !rows.is_empty() {
                break false;
            }
            rows.push(row);
        };
        rows.reverse();
        Ok((rows, start))
    }

    /// Discard only cached data. Outstanding revisions still belong to the actor.
    pub fn evict(&mut self) {
        self.resident = None;
    }

    async fn tail(&mut self, status: Status) -> Result<&Tail> {
        let mut tx = self.pin().await?;
        if self
            .resident
            .as_ref()
            .is_none_or(|tail| tail.status != status)
        {
            let (mut rows, mut start) = self.newest(&mut tx, self.next, HOT_TAIL).await?;
            session_attention::prepare_restored_log(&mut rows, status, true, &mut start);
            self.resident = Some(Tail {
                status,
                rows,
                start,
            });
        }
        Ok(self.resident.as_ref().expect("resident tail"))
    }

    pub async fn snapshot(&mut self, status: Status) -> Result<(Vec<Envelope>, bool)> {
        let tail = self.tail(status).await?;
        Ok(bounded_snapshot(&tail.rows, tail.start))
    }

    /// Exclusive cursors. With 'after', start at its successor, otherwise
    /// return the last rows before the upper bound.
    pub async fn log_window(
        &mut self,
        status: Status,
        after: Option<u64>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<Envelope>, bool)> {
        let tail = self.tail(status).await?;
        let end = tail
            .rows
            .partition_point(|e| before.is_none_or(|n| e.seq < n));
        let start = after.map_or_else(
            || end.saturating_sub(limit),
            |n| tail.rows[..end].partition_point(|e| e.seq <= n),
        );
        let end = end.min(start.saturating_add(limit));
        Ok((tail.rows[start..end].to_vec(), tail.start && start == 0))
    }
}

#[cfg(test)]
mod tests;
