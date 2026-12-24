//! Durable transcript anchors (docs/background-tasks.md#durable-anchors).
//!
//! The table is append-only per `(session, key)`: the first anchor wins and is
//! never moved. Rows are written in the same transaction as their event batch
//! (see `upsert_event_batch_with_anchors`) and deleted with the transcript.

use super::transcripts::{MovedAnchor, Row};
use super::{
    PostgresStorage, SqliteStorage, StorageBackend, Store,
    ledger_place::from_place,
    managed_calls::ledger::{CallTables, reads},
};
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::store::observed_sql as sql;
use crate::transcript_anchors::{
    AnchorWrite, BACKFILL_SENTINEL, CALL_PREFIX, METRICS, SUBAGENT_PREFIX, SUBAGENT_UPDATE,
    snapshot_order,
};
use anyhow::{Context as _, Result};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

/// Rows read per page when scanning a session's anchored subagents.
const ANCHOR_PAGE_ROWS: usize = 500;

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn decode(session_id: &str, seq: i64, mut payload: serde_json::Value) -> Option<Envelope> {
    let cmid = crate::persistence::take_persisted_cmid(&mut payload);
    match serde_json::from_value::<Event>(payload) {
        Ok(event) => Some(Envelope {
            session_id: session_id.to_owned(),
            seq: u64::try_from(seq).ok()?,
            event,
            cmid,
        }),
        Err(error) => {
            tracing::warn!(%error, session = %session_id, seq, "skipping undecodable anchor row");
            None
        }
    }
}

/// The current (in-place replaced) row of one anchored subagent.
#[derive(Debug, Clone)]
pub struct AnchoredRow {
    pub key: String,
    pub anchor_seq: u64,
    pub update: serde_json::Value,
}

fn anchored(
    session_id: &str,
    key: String,
    seq: i64,
    payload: serde_json::Value,
) -> Option<AnchoredRow> {
    let envelope = decode(session_id, seq, payload)?;
    let Event::Update { update } = envelope.event else {
        return None;
    };
    Some(AnchoredRow {
        key,
        anchor_seq: envelope.seq,
        update,
    })
}

/// The same from a row of the ledger.
fn moved(session_id: &str, key: String, row: Row) -> Option<AnchoredRow> {
    anchored(session_id, key, i64::try_from(row.seq).ok()?, row.payload)
}

/// The newest of both places. Each comes with the newest first.
fn newest<T>(
    main: Vec<(i64, T)>,
    moved: impl IntoIterator<Item = (i64, T)>,
    limit: usize,
) -> Vec<T> {
    let mut all = main;
    all.extend(moved);
    all.sort_by_key(|(at_ms, _)| std::cmp::Reverse(*at_ms));
    all.truncate(limit);
    all.into_iter().map(|(_, one)| one).collect()
}

impl Store {
    /// The durable anchor seq of one key.
    pub async fn transcript_anchor(&self, session_id: &str, key: &str) -> Result<Option<u64>> {
        METRICS.store_lookups.fetch_add(1, Ordering::Relaxed);
        if let Some(row) = self.moved_anchor(session_id, key).await? {
            return Ok(row.map(|row| row.seq));
        }
        dispatch!(self, transcript_anchor(session_id, key))
    }

    /// Anchors for the Hub to warm at start, newest first.
    pub async fn recent_transcript_anchors(&self, limit: usize) -> Result<Vec<AnchorWrite>> {
        let main = dispatch!(self, recent_transcript_anchors(limit))?;
        let moved = self.moved_or_none("", limit, false).await;
        let moved = moved.into_iter().map(|one| {
            let anchor = AnchorWrite {
                session_id: one.session_id,
                key: one.key,
                seq: one.row.seq,
                rebase: false,
            };
            (one.row.at_ms, anchor)
        });
        Ok(newest(main, moved, limit))
    }

    /// Scan a session's rows from before the table existed once: the earliest
    /// `cowboy_subagent` row of each child becomes its anchor and takes that
    /// child's newest snapshot, because a writer restart or the old 4,096-child
    /// clear left later rows holding the current state. The superseded rows
    /// stay in history; clients merge them by id. Returns the number of anchors
    /// found, or `None` when the session was scanned before.
    pub async fn backfill_subagent_anchors(&self, session_id: &str) -> Result<Option<usize>> {
        // Focused bootstrap and subagent lookup both consult this one-time
        // marker. On SQLite a completed scan is a WAL read, not a reason to
        // queue behind BEGIN IMMEDIATE. Clear atomically reinstates the marker;
        // an absent marker still takes the original transaction and rechecks
        // before scanning or writing anything.
        if self.has_sqlite_backfill_marker(session_id).await? {
            return Ok(None);
        }
        self.backfill_missing_subagent_anchors(session_id).await
    }

    pub(super) async fn has_sqlite_backfill_marker(&self, session_id: &str) -> Result<bool> {
        // The import has settled the anchors of a moved session.
        if self.is_in_ledger(session_id).await? {
            return Ok(true);
        }
        if let StorageBackend::Sqlite(db) = &self.backend {
            return Ok(db
                .transcript_anchor(session_id, BACKFILL_SENTINEL)
                .await?
                .is_some());
        }
        Ok(false)
    }

    pub(super) async fn backfill_missing_subagent_anchors(
        &self,
        session_id: &str,
    ) -> Result<Option<usize>> {
        let _changing = self.rebuilding(session_id);
        let found = dispatch!(self, backfill_subagent_anchors(session_id))?;
        if let Some(count) = found {
            METRICS
                .backfills
                .fetch_add(u64::try_from(count).unwrap_or(0), Ordering::Relaxed);
        }
        Ok(found)
    }

    /// The anchored subagent rows of a session (the latest durable snapshot of
    /// each child, at its anchor) that `keep` retains. The whole set is scanned
    /// in pages, so a long session is never silently cut short.
    pub async fn subagent_anchor_rows(
        &self,
        session_id: &str,
        keep: impl Fn(&AnchoredRow) -> bool,
    ) -> Result<Vec<AnchoredRow>> {
        let mut rows = Vec::new();
        let mut from = 0;
        while let Some(page) = self
            .moved_anchored(session_id, SUBAGENT_PREFIX, from, ANCHOR_PAGE_ROWS)
            .await?
        {
            let full = page.len() == ANCHOR_PAGE_ROWS;
            for (key, row) in page {
                from = row.seq + 1;
                rows.extend(moved(session_id, key, row).filter(|row| keep(row)));
            }
            if !full {
                return Ok(rows);
            }
        }
        rows.clear();
        let mut after = -1;
        loop {
            let page = dispatch!(
                self,
                subagent_anchor_page(session_id, after, ANCHOR_PAGE_ROWS)
            )?;
            let full = page.len() == ANCHOR_PAGE_ROWS;
            for (key, seq, payload) in page {
                after = seq;
                if let Some(row) = anchored(session_id, key, seq, payload)
                    && keep(&row)
                {
                    rows.push(row);
                }
            }
            if !full {
                return Ok(rows);
            }
        }
    }

    /// The anchors of moved sessions, for what a start only warms. Without the
    /// ledger the other sessions keep theirs, and a moved one is unavailable
    /// anyway.
    async fn moved_or_none(
        &self,
        prefix: &str,
        limit: usize,
        with_content: bool,
    ) -> Vec<MovedAnchor> {
        let moved = self.all_moved_anchors(prefix, limit, with_content).await;
        moved.unwrap_or_else(|error| {
            tracing::warn!(error = %format!("{error:#}"), "the anchors of moved sessions cannot be read");
            Vec::new()
        })
    }

    /// The anchored rows of the named children only.
    pub async fn subagent_anchor_rows_for(
        &self,
        session_id: &str,
        children: &[String],
    ) -> Result<Vec<AnchoredRow>> {
        let mut rows = Vec::with_capacity(children.len());
        for child in children {
            let key = format!("{SUBAGENT_PREFIX}{child}");
            if let Some(row) = self.moved_anchor(session_id, &key).await? {
                rows.extend(row.and_then(|row| moved(session_id, key, row)));
                continue;
            }
            if let Some((seq, payload)) = dispatch!(self, subagent_anchor_row(session_id, &key))?
                && let Some(row) = anchored(session_id, key, seq, payload)
            {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// The latest durable snapshots across sessions, newest anchors first, as
    /// `(session, row)`. A restarted Hub fences replays against them.
    pub async fn recent_subagent_snapshots(
        &self,
        limit: usize,
    ) -> Result<Vec<(String, AnchoredRow)>> {
        let main = dispatch!(self, recent_subagent_snapshots(limit))?;
        let main = main
            .into_iter()
            .filter_map(|(at_ms, session_id, key, seq, payload)| {
                let row = anchored(&session_id, key, seq, payload)?;
                Some((at_ms, (session_id, row)))
            });
        let moved_rows = self.moved_or_none(SUBAGENT_PREFIX, limit, true).await;
        let moved_rows = moved_rows.into_iter().filter_map(|one| {
            let at_ms = one.row.at_ms;
            let row = moved(&one.session_id, one.key, one.row)?;
            Some((at_ms, (one.session_id, row)))
        });
        Ok(newest(main.collect(), moved_rows, limit))
    }

    /// The newest admitted Call. Calls at or below it when anchors first ran
    /// never had one.
    pub async fn managed_call_admission_high_water(&self) -> Result<i64> {
        from_place!(
            self,
            CallTables,
            dispatch!(self, managed_call_admission_high_water()),
            reads::last_admission
        )
    }

    /// Calls whose parent transcript should hold an anchor row and does not, as
    /// `(parent_session_id, call_id)`: not dismissed, and either admitted after
    /// `since_admission` or still active. Bounded; oldest first.
    pub async fn calls_missing_anchor(
        &self,
        since_admission: i64,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        let mut missing = Vec::new();
        let mut after = -1;
        while missing.len() < limit {
            let page = self.calls_to_anchor(since_admission, after, limit).await?;
            let full = page.len() == limit;
            for (order, parent, call, is_moved) in page {
                after = order;
                if missing.len() < limit
                    && (!is_moved || self.moved_call_lacks(&parent, &call).await)
                {
                    missing.push((parent, call));
                }
            }
            if !full {
                break;
            }
        }
        Ok(missing)
    }

    /// Calls to look at, and whether that means a look into the ledger. The parent of
    /// a moved call can still have its transcript in the main Store.
    async fn calls_to_anchor(
        &self,
        since: i64,
        after: i64,
        limit: usize,
    ) -> Result<Vec<(i64, String, String, bool)>> {
        let stay = self.stay::<CallTables>().await?;
        let Some(home) = stay.home() else {
            return dispatch!(self, calls_missing_anchor(since, after, limit));
        };
        let read = move |db: &_| reads::to_anchor(db, since, after, limit);
        let calls = home.read::<CallTables, _>(read).await?;
        let calls = calls.into_iter();
        Ok(calls
            .map(|(order, parent, call)| (order, parent, call, true))
            .collect())
    }

    /// Whether the parent has moved and has no row of the Call. An answer that
    /// cannot be had now is no: a second row would stay, and the next start asks
    /// again.
    async fn moved_call_lacks(&self, parent: &str, call: &str) -> bool {
        let key = format!("{CALL_PREFIX}{call}");
        match self.transcript_anchor(parent, &key).await {
            Ok(row) => row.is_none(),
            Err(error) => {
                tracing::warn!(session = parent, error = %format!("{error:#}"), "the Call rows of a moved session cannot be read");
                false
            }
        }
    }
}

macro_rules! implementation {
    ($backend:ty, $subagent_rows_filter:literal, $begin:literal) => {
        impl $backend {
            async fn transcript_anchor(&self, session_id: &str, key: &str) -> Result<Option<u64>> {
                let seq: Option<i64> = sql::query_scalar(
                    "SELECT seq FROM transcript_anchors WHERE session_id = $1 AND anchor_key = $2",
                )
                .bind(session_id)
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .context("SELECT transcript anchor")?;
                Ok(seq.and_then(|seq| u64::try_from(seq).ok()))
            }

            /// The old anchors of a session with a mark no longer count.
            async fn recent_transcript_anchors(
                &self,
                limit: usize,
            ) -> Result<Vec<(i64, AnchorWrite)>> {
                let rows: Vec<(i64, String, String, i64)> = sql::query_as(
                    "SELECT a.created_at_ms, a.session_id, a.anchor_key, a.seq FROM transcript_anchors a \
                     WHERE a.anchor_key <> $1 AND NOT EXISTS (SELECT 1 FROM settings \
                       WHERE key = 'transcript_ledger:session:' || a.session_id) \
                     ORDER BY a.created_at_ms DESC LIMIT $2",
                )
                .bind(BACKFILL_SENTINEL)
                .bind(i64::try_from(limit).unwrap_or(i64::MAX))
                .fetch_all(&self.pool)
                .await
                .context("SELECT recent transcript anchors")?;
                Ok(rows
                    .into_iter()
                    .filter_map(|(at_ms, session_id, key, seq)| {
                        let seq = u64::try_from(seq).ok()?;
                        Some((at_ms, AnchorWrite { session_id, key, seq, rebase: false }))
                    })
                    .collect())
            }

            async fn backfill_subagent_anchors(&self, session_id: &str) -> Result<Option<usize>> {
                // Reads before it writes: a SQLite snapshot upgraded after another
                // commit fails at once, whatever the busy timeout says.
                let mut tx = sql::labeled_begin(&self.pool, $begin, "transcript_anchors::backfill_subagent_anchors").await.context("begin anchor backfill")?;
                let done: bool = sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM transcript_anchors WHERE session_id = $1 AND anchor_key = $2)",
                )
                .bind(session_id)
                .bind(BACKFILL_SENTINEL)
                .fetch_one(&mut *tx)
                .await
                .context("SELECT anchor backfill sentinel")?;
                if done {
                    return Ok(None);
                }
                let exists: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id = $1)")
                    .bind(session_id)
                    .fetch_one(&mut *tx)
                    .await?;
                if !exists {
                    return Ok(Some(0));
                }
                let rows: Vec<(i64, serde_json::Value)> = sql::query_as(concat!(
                    "SELECT seq, payload FROM events WHERE session_id = $1 AND ",
                    $subagent_rows_filter, " ORDER BY seq"
                ))
                .bind(session_id)
                .bind(SUBAGENT_UPDATE)
                .fetch_all(&mut *tx)
                .await
                .context("SELECT legacy subagent rows")?;
                // child -> (earliest seq, seq of the newest snapshot, its order)
                let mut children: BTreeMap<String, (i64, i64, (u64, u64))> = BTreeMap::new();
                for (seq, payload) in &rows {
                    let Some(update) = payload.get("update") else { continue };
                    let Some(child) = update
                        .get("sessionId")
                        .and_then(serde_json::Value::as_str)
                        .filter(|child| crate::transcript_anchors::valid_id(child))
                    else {
                        continue;
                    };
                    let order = snapshot_order(update);
                    children
                        .entry(child.to_owned())
                        .and_modify(|(_, newest, best)| {
                            if order >= *best {
                                *newest = *seq;
                                *best = order;
                            }
                        })
                        .or_insert((*seq, *seq, order));
                }
                let created = now_ms();
                let mut found = 0;
                for (child, (anchor, newest, _)) in children {
                    let inserted = sql::query(
                        "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms, agent_no) \
                         VALUES ($1, $2, $3, $4, COALESCE((SELECT agent_no FROM session_agent_segments WHERE session_id=$1 AND start_seq<=$3 ORDER BY start_seq DESC LIMIT 1),1)) ON CONFLICT(session_id, anchor_key) DO NOTHING",
                    )
                    .bind(session_id)
                    .bind(format!("{SUBAGENT_PREFIX}{child}"))
                    .bind(anchor)
                    .bind(created)
                    .execute(&mut *tx)
                    .await
                    .context("INSERT backfilled anchor")?;
                    if inserted.rows_affected() != 1 {
                        continue;
                    }
                    found += 1;
                    if newest != anchor {
                        sql::query(
                            "UPDATE events SET payload = \
                             (SELECT newest.payload FROM events newest \
                              WHERE newest.session_id = $1 AND newest.seq = $2) \
                             WHERE session_id = $1 AND seq = $3",
                        )
                        .bind(session_id)
                        .bind(newest)
                        .bind(anchor)
                        .execute(&mut *tx)
                        .await
                        .context("UPDATE backfilled anchor row")?;
                    }
                }
                sql::query(
                    "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms) \
                     VALUES ($1, $2, 0, $3) ON CONFLICT(session_id, anchor_key) DO NOTHING",
                )
                .bind(session_id)
                .bind(BACKFILL_SENTINEL)
                .bind(created)
                .execute(&mut *tx)
                .await
                .context("INSERT anchor backfill sentinel")?;
                sql::commit(tx).await.context("commit anchor backfill")?;
                Ok(Some(found))
            }

            async fn subagent_anchor_page(
                &self,
                session_id: &str,
                after: i64,
                limit: usize,
            ) -> Result<Vec<(String, i64, serde_json::Value)>> {
                sql::query_as(
                    "SELECT a.anchor_key, a.seq, e.payload FROM transcript_anchors a \
                     JOIN events e ON e.session_id = a.session_id AND e.seq = a.seq \
                     WHERE a.session_id = $1 AND a.anchor_key LIKE $2 AND a.seq > $3 \
                     ORDER BY a.seq LIMIT $4",
                )
                .bind(session_id)
                .bind(format!("{SUBAGENT_PREFIX}%"))
                .bind(after)
                .bind(i64::try_from(limit).unwrap_or(i64::MAX))
                .fetch_all(&self.pool)
                .await
                .context("SELECT anchored subagent rows")
            }

            async fn subagent_anchor_row(
                &self,
                session_id: &str,
                key: &str,
            ) -> Result<Option<(i64, serde_json::Value)>> {
                sql::query_as(
                    "SELECT a.seq, e.payload FROM transcript_anchors a \
                     JOIN events e ON e.session_id = a.session_id AND e.seq = a.seq \
                     WHERE a.session_id = $1 AND a.anchor_key = $2",
                )
                .bind(session_id)
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .context("SELECT anchored subagent row")
            }

            async fn recent_subagent_snapshots(
                &self,
                limit: usize,
            ) -> Result<Vec<(i64, String, String, i64, serde_json::Value)>> {
                sql::query_as(
                    "SELECT a.created_at_ms, a.session_id, a.anchor_key, a.seq, e.payload \
                     FROM transcript_anchors a \
                     JOIN events e ON e.session_id = a.session_id AND e.seq = a.seq \
                     WHERE a.anchor_key LIKE $1 AND NOT EXISTS (SELECT 1 FROM settings \
                       WHERE key = 'transcript_ledger:session:' || a.session_id) ORDER BY a.created_at_ms DESC LIMIT $2",
                )
                .bind(format!("{SUBAGENT_PREFIX}%"))
                .bind(i64::try_from(limit).unwrap_or(i64::MAX))
                .fetch_all(&self.pool)
                .await
                .context("SELECT recent subagent snapshots")
            }

            async fn managed_call_admission_high_water(&self) -> Result<i64> {
                sql::query_scalar("SELECT COALESCE(MAX(admission_order), 0) FROM managed_agent_calls")
                    .fetch_one(&self.pool)
                    .await
                    .context("SELECT managed call admission high water")
            }

            async fn calls_missing_anchor(
                &self,
                since_admission: i64,
                after: i64,
                limit: usize,
            ) -> Result<Vec<(i64, String, String, bool)>> {
                // The old anchors of a parent with a mark tell nothing.
                sql::query_as(
                    "SELECT c.admission_order, c.parent_session_id, c.call_id, m.key IS NOT NULL \
                     FROM managed_agent_calls c \
                     JOIN sessions s ON s.id = c.parent_session_id \
                     LEFT JOIN settings m ON m.key = 'transcript_ledger:session:' || c.parent_session_id \
                     WHERE c.dismissed = FALSE AND c.admission_order > $4 \
                       AND (c.admission_order > $2 OR c.state IN \
                         ('queued', 'starting', 'running', 'waiting_input', 'stopping')) \
                       AND (m.key IS NOT NULL OR NOT EXISTS (SELECT 1 FROM transcript_anchors a \
                         WHERE a.session_id = c.parent_session_id AND a.anchor_key = $1 || c.call_id)) \
                     ORDER BY c.admission_order LIMIT $3",
                )
                .bind(CALL_PREFIX)
                .bind(since_admission)
                .bind(i64::try_from(limit).unwrap_or(i64::MAX))
                .bind(after)
                .fetch_all(&self.pool)
                .await
                .context("SELECT calls missing transcript anchors")
            }
        }
    };
}

implementation!(
    PostgresStorage,
    "payload->'update'->>'sessionUpdate' = $2",
    "BEGIN"
);
implementation!(
    SqliteStorage,
    "json_extract(payload, '$.update.sessionUpdate') = $2",
    "BEGIN IMMEDIATE"
);

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr as _;
    use std::time::Duration;

    #[tokio::test]
    async fn completed_backfill_is_readable_while_sqlite_writer_is_held() {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", root.path().join("anchors.sqlite").display());
        let mut store = Store::connect(&url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        for id in ["warm", "legacy"] {
            store
                .insert_session(&crate::store::fixtures::session(id))
                .await
                .unwrap();
        }
        assert_eq!(
            store.backfill_subagent_anchors("warm").await.unwrap(),
            Some(0)
        );
        // The production file-backed pool uses WAL. Give the contender a
        // zero busy timeout so attempting any writer admission fails, rather
        // than using elapsed time as a regression assertion.
        let StorageBackend::Sqlite(db) = &mut store.backend else {
            unreachable!();
        };
        let writer_pool = db.pool.clone();
        db.pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::from_str(&url)
                    .unwrap()
                    .busy_timeout(Duration::ZERO),
            )
            .await
            .unwrap();
        let writer = writer_pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert_eq!(store.backfill_subagent_anchors("warm").await.unwrap(), None);
        // An unfinished backfill must still be admitted through the writer.
        let busy = store.backfill_subagent_anchors("legacy").await.unwrap_err();
        assert_eq!(
            busy.downcast_ref::<sqlx::Error>()
                .and_then(sqlx::Error::as_database_error)
                .and_then(sqlx::error::DatabaseError::code)
                .as_deref(),
            Some("5")
        );
        writer.rollback().await.unwrap();
        assert_eq!(
            store.backfill_subagent_anchors("legacy").await.unwrap(),
            Some(0)
        );
    }
}
