//! Where the cache events are: with the facts of Evals. On PostgreSQL that is
//! the same table as before. On SQLite it is `evals.sqlite`.
use anyhow::{Context as _, Result};
use sqlx::SqlitePool;

use super::super::StorageBackend;
use super::super::eval_facts::EvalLedger;
use super::{RETENTION_MS, Store, sql};

const COPY_ROWS: i64 = 2_000;

#[derive(sqlx::FromRow)]
struct Row {
    session_id: String,
    event_id: String,
    owner_user_id: String,
    provider: String,
    account_id: String,
    native_session_id: Option<String>,
    turn_id: Option<String>,
    /// Rows from before the number was recorded have none.
    agent_no: Option<i32>,
    at_ms: i64,
    kind: String,
    payload: String,
}

impl Store {
    /// The place of the cache events, with everything the main database still
    /// has. After an error rows may be missing, so nobody may read then. The
    /// next call tries again.
    pub(super) async fn cache_events(&self) -> Result<&EvalLedger> {
        let ledger = self.eval_ledger()?;
        self.cache_events_copied()
            .get_or_try_init(|| self.copy_cache_events(ledger))
            .await
            .context("copy the cache events of the main database")?;
        Ok(ledger)
    }

    /// Each process does this once: a release from before the move may have
    /// written to the main database in between. The rows there stay until they
    /// expire.
    async fn copy_cache_events(&self, ledger: &EvalLedger) -> Result<()> {
        if let (StorageBackend::Sqlite(main), EvalLedger::Sqlite(evals)) = (&self.backend, ledger) {
            let since = chrono::Utc::now().timestamp_millis() - RETENTION_MS;
            let copied = copy(&main.pool, evals.writer(), since).await?;
            if copied > 0 {
                tracing::info!(rows = copied, "copied cache events to evals.sqlite");
            }
        }
        Ok(())
    }

    /// The first `sess-N` after those of the cache events in `evals.sqlite`.
    /// The backend counts those of its own database.
    pub(in crate::store) async fn next_number_of_cache_events(&self) -> Result<u64> {
        let Ok(EvalLedger::Sqlite(evals)) = self.eval_ledger() else {
            return Ok(1);
        };
        let max: Option<i64> = sql::query_scalar(
            "SELECT max(CAST(substr(session_id, 6) AS INTEGER)) FROM session_cache_events
             WHERE session_id LIKE 'sess-%' AND substr(session_id, 6) <> ''
               AND substr(session_id, 6) NOT GLOB '*[^0-9]*'",
        )
        .fetch_one(evals.readers())
        .await?;
        Ok(max
            .and_then(|number| u64::try_from(number).ok())
            .map_or(1, |number| number.saturating_add(1)))
    }
}

async fn copy(main: &SqlitePool, evals: &SqlitePool, since: i64) -> Result<u64> {
    let mut after = (String::new(), String::new(), String::new());
    let mut copied = 0;
    loop {
        let rows: Vec<Row> = sql::query_as(
            "SELECT session_id,event_id,owner_user_id,provider,account_id,native_session_id,
                    turn_id,agent_no,at_ms,kind,payload FROM session_cache_events
             WHERE at_ms >= $1 AND (session_id,event_id,kind) > ($2,$3,$4)
             ORDER BY session_id,event_id,kind LIMIT $5",
        )
        .bind(since)
        .bind(&after.0)
        .bind(&after.1)
        .bind(&after.2)
        .bind(COPY_ROWS)
        .fetch_all(main)
        .await?;
        let Some(last) = rows.last() else {
            return Ok(copied);
        };
        after = (
            last.session_id.clone(),
            last.event_id.clone(),
            last.kind.clone(),
        );
        let mut tx = sql::immediate(evals, "copy_cache_events").await?;
        for row in rows {
            copied += sql::query(
                "INSERT INTO session_cache_events
                    (session_id,event_id,owner_user_id,provider,account_id,native_session_id,
                     turn_id,agent_no,at_ms,kind,payload)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
                 ON CONFLICT (session_id,event_id,kind) DO NOTHING",
            )
            .bind(row.session_id)
            .bind(row.event_id)
            .bind(row.owner_user_id)
            .bind(row.provider)
            .bind(row.account_id)
            .bind(row.native_session_id)
            .bind(row.turn_id)
            .bind(row.agent_no)
            .bind(row.at_ms)
            .bind(row.kind)
            .bind(row.payload)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
        sql::commit(tx).await?;
    }
}
