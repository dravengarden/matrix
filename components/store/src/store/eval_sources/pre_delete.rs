//! Preserve completed turns before Clear or purge destroys their source.

use std::collections::HashMap;

use anyhow::Result;

use super::{Store, millis, sql};

type Checkpoint = Option<(i64, i64)>;

async fn project_session_before_delete(store: &Store, session: &str) -> Result<Checkpoint> {
    loop {
        // Keep the projector's query and ledger futures out of the
        // persistence worker's Clear and purge futures, even in mode off.
        let progress = Box::pin(store.project_eval_session_batch(session, None)).await?;
        if !progress.more {
            return Ok(progress.checkpoint);
        }
        tokio::task::yield_now().await;
    }
}

async fn project_candidates(
    store: &Store,
    sessions: &[String],
) -> Result<HashMap<String, Checkpoint>> {
    let mut checkpoints = HashMap::with_capacity(sessions.len());
    for session in sessions {
        checkpoints.insert(
            session.clone(),
            project_session_before_delete(store, session).await?,
        );
    }
    Ok(checkpoints)
}

fn completed_turn_query(postgres: bool) -> String {
    let created = millis("s.created_at", postgres);
    format!(
        "SELECT {created}, e.seq
         FROM events e JOIN sessions s ON s.id = e.session_id
         WHERE e.session_id = $1 AND e.payload->>'kind' = 'turn_end'
         ORDER BY e.seq DESC LIMIT 1",
    )
}

fn covered(projected: Checkpoint, actual: Checkpoint) -> bool {
    actual.is_none_or(|(created, seq)| {
        projected.is_some_and(|(previous_created, previous_seq)| {
            previous_created == created && previous_seq >= seq
        })
    })
}

macro_rules! pre_delete {
    (
        $clear:ident, $purge:ident, $db:ty, $pool:ty, $begin:expr,
        $postgres:literal, $guard:expr,
        $( $arg:ident: $ty:ty ),+
    ) => {
        pub(in crate::store) async fn $clear<'a>(
            store: &Store,
            pool: &'a $pool,
            session: &str,
            clear_transcript: bool,
        ) -> Result<sqlx::Transaction<'a, $db>> {
            let begin = $begin;
            if !clear_transcript || !store.evals_mode().enabled() {
                return Ok(begin(pool).await?);
            }
            let latest = completed_turn_query($postgres);
            loop {
                let projected = project_session_before_delete(store, session).await?;
                let mut tx = begin(pool).await?;
                // In PG the row lock also fences event appends through their
                // session FK. SQLite's immediate transaction fences writers.
                if !$guard.is_empty() {
                    sql::query($guard).bind(session).fetch_optional(&mut *tx).await?;
                }
                let actual = sql::query_as(&latest).bind(session).fetch_optional(&mut *tx).await?;
                if covered(projected, actual) {
                    return Ok(tx);
                }
                tx.rollback().await?;
            }
        }

        pub(in crate::store) async fn $purge<'a>(
            store: &Store,
            pool: &'a $pool,
            select: &str,
            $( $arg: $ty ),+
        ) -> Result<(sqlx::Transaction<'a, $db>, Vec<String>)> {
            let begin = $begin;
            let enabled = store.evals_mode().enabled();
            let latest = completed_turn_query($postgres);
            loop {
                let checkpoints = if enabled {
                    let unlocked = select.strip_suffix(" FOR UPDATE").unwrap_or(select);
                    let sessions: Vec<String> = sql::query_scalar(unlocked)
                        $(.bind($arg))+
                        .fetch_all(pool).await?;
                    project_candidates(store, &sessions).await?
                } else {
                    HashMap::new()
                };
                let mut tx = begin(pool).await?;
                let candidates: Vec<String> = sql::query_scalar(select)
                    $(.bind($arg))+
                    .fetch_all(&mut *tx).await?;
                let mut ready = true;
                if enabled {
                    for session in &candidates {
                        let actual = sql::query_as(&latest).bind(session)
                            .fetch_optional(&mut *tx).await?;
                        if !covered(checkpoints.get(session).copied().flatten(), actual) {
                            ready = false;
                            break;
                        }
                    }
                }
                if ready {
                    return Ok((tx, candidates));
                }
                tx.rollback().await?;
            }
        }
    };
}

pre_delete!(
    begin_clear_pg, begin_purge_pg, sqlx::Postgres, sqlx::PgPool, sql::begin,
    true, "SELECT id FROM sessions WHERE id = $1 FOR UPDATE", days: i32
);

async fn begin_sqlite(
    pool: &sqlx::SqlitePool,
) -> std::result::Result<sqlx::Transaction<'static, sqlx::Sqlite>, sqlx::Error> {
    sql::immediate(pool, "eval_sources::pre_delete").await
}

pre_delete!(
    begin_clear_sqlite, begin_purge_sqlite, sqlx::Sqlite, sqlx::SqlitePool, begin_sqlite,
    false, "", retention_ms: i64, now_ms: i64
);

impl Store {
    /// Hard-purge expired soft-deleted sessions. Their `prompt_dispatches`
    /// rows are deleted inside the same purge transaction for exactly the
    /// purged set, so no cross-statement snapshot can strand or drop them.
    pub async fn purge_deleted(&self, retention_days: i64) -> Result<u64> {
        let purged = match &self.backend {
            crate::store::StorageBackend::Postgres(backend) => {
                crate::store::session_lineage::purge_deleted_pg(self, backend, retention_days)
                    .await?
            }
            crate::store::StorageBackend::Sqlite(backend) => {
                crate::store::session_lineage::purge_deleted_sqlite(self, backend, retention_days)
                    .await?
            }
        };
        self.purge_orphaned_prompt_dispatches(crate::store::prompt_dispatches::ORPHAN_GRACE_MS)
            .await?;
        Ok(purged)
    }
}
