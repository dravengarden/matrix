//! Preserve completed turns before Clear or purge destroys their source.

use std::collections::{HashMap, HashSet};

use anyhow::{Context as _, Result};

use super::{Store, millis, sql};
use crate::store::native_conversation_purges::children::{Children, named_children};
use crate::store::transcript_steps::TURN_END;
use crate::store::transcripts::{Find, Order, Transcript, Within};

type Checkpoint = Option<(i64, i64)>;

async fn project_session_before_delete(store: &Store, session: &str) -> Result<Checkpoint> {
    loop {
        // Keep the projector's query and ledger futures out of the
        // persistence worker's Clear and purge futures, even in mode off.
        let progress = Box::pin(store.project_eval_session(session, None, true)).await?;
        if !progress.more {
            return Ok(progress.checkpoint);
        }
        tokio::task::yield_now().await;
    }
}

/// What was read before the transaction that deletes a transcript.
#[derive(Default)]
pub(in crate::store) struct Prepared {
    evals: Checkpoint,
    /// The last turn whose cache fact is kept, where the transaction cannot do it.
    facts_until: Option<u64>,
    moved: Option<Leaving>,
}

/// The transcript of a moved session, which that transaction cannot read.
struct Leaving {
    last_turn: Option<u64>,
    children: Children,
}

impl Prepared {
    /// Nothing is known of a transcript that nobody can read.
    fn lost() -> Self {
        Self {
            moved: Some(Leaving {
                last_turn: None,
                children: Children::default(),
            }),
            ..Self::default()
        }
    }

    /// The child conversations that a moved session names.
    pub(in crate::store) fn children(&self) -> Option<&Children> {
        self.moved.as_ref().map(|moved| &moved.children)
    }
}

async fn last_turn(rows: &mut Transcript<'_>) -> Result<Option<u64>> {
    let last = Find {
        kinds: &[TURN_END],
        order: Order::Newest,
        limit: 1,
        ..Find::default()
    };
    Ok(rows.outline(&last).await?.pop().map(|row| row.seq))
}

/// The facts are in another file, so they must be there before the transaction
/// that deletes their source.
async fn keep_facts(store: &Store, session: &str) -> Result<Option<u64>> {
    let last = last_turn(&mut store.transcript(session).await?).await?;
    store.project_missing_turns(session).await?;
    Ok(last)
}

async fn prepare(store: &Store, session: &str, evals: bool) -> Result<Prepared> {
    let evals = if evals {
        project_session_before_delete(store, session).await?
    } else {
        None
    };
    if !store.transcript_moved(session).await? {
        let facts_until = keep_facts(store, session).await?;
        return Ok(Prepared {
            evals,
            facts_until,
            moved: None,
        });
    }
    store.project_missing_turns(session).await?;
    let segments = store.agent_segments(session).await?;
    let mut rows = store.transcript(session).await?;
    let moved = Leaving {
        last_turn: last_turn(&mut rows).await?,
        children: named_children(&mut rows, &segments).await?,
    };
    Ok(Prepared {
        evals,
        facts_until: None,
        moved: Some(moved),
    })
}

/// Whether the owner gave the session up, and it is not just the whole ledger
/// that cannot be read now.
async fn may_lose(store: &Store, session: &str) -> Result<bool> {
    Ok(store.is_abandoned(session).await? && store.ledger_answers().await.is_ok())
}

/// Every candidate that can be deleted. A moved session that cannot be read is
/// left out and stays.
async fn prepare_candidates(
    store: &Store,
    sessions: Vec<String>,
    evals: bool,
) -> Result<(HashMap<String, Prepared>, HashSet<String>)> {
    let (mut prepared, mut kept) = (HashMap::new(), HashSet::new());
    for session in sessions {
        match prepare(store, &session, evals).await {
            Ok(ready) => {
                prepared.insert(session, ready);
            }
            Err(error) if may_lose(store, &session).await? => {
                tracing::warn!(
                    error = %format_args!("{error:#}"),
                    session = %session,
                    "a broken session is purged without its last turns and child conversations"
                );
                prepared.insert(session, Prepared::lost());
            }
            Err(error) if store.transcript_moved(&session).await? => {
                tracing::warn!(
                    error = %format_args!("{error:#}"),
                    session = %session,
                    "an expired session is not purged: its transcript cannot be read"
                );
                kept.insert(session);
            }
            Err(error) => return Err(error),
        }
    }
    Ok((prepared, kept))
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
        $clear:ident, $purge:ident, $ready:ident, $db:ty, $pool:ty, $begin:expr,
        $postgres:literal, $guard:expr,
        $( $arg:ident: $ty:ty ),+
    ) => {
        /// Whether everything that `tx` is about to delete was seen before it.
        async fn $ready(
            tx: &mut sqlx::Transaction<'_, $db>,
            session: &str,
            prepared: Option<&Prepared>,
            evals: bool,
        ) -> Result<bool> {
            let last = match Store::transcript_in(&mut **tx, session).await? {
                Within::Here(mut rows) if evals || !$postgres => {
                    let last = last_turn(&mut rows).await?;
                    if !$postgres && last > prepared.and_then(|ready| ready.facts_until) {
                        return Ok(false);
                    }
                    last
                }
                Within::Here(_) => return Ok(true),
                Within::Moved => match prepared.and_then(|ready| ready.moved.as_ref()) {
                    Some(moved) => moved.last_turn,
                    None => return Ok(false),
                },
            };
            let Some(last) = last.filter(|_| evals) else {
                return Ok(true);
            };
            let created = millis("created_at", $postgres);
            let created: Option<i64> =
                sql::query_scalar(&format!("SELECT {created} FROM sessions WHERE id = $1"))
                    .bind(session)
                    .fetch_optional(&mut **tx)
                    .await?;
            let actual = created.zip(Some(i64::try_from(last)?));
            Ok(covered(prepared.and_then(|ready| ready.evals), actual))
        }

        pub(in crate::store) async fn $clear<'a>(
            store: &Store,
            pool: &'a $pool,
            session: &str,
            clear_transcript: bool,
        ) -> Result<(sqlx::Transaction<'a, $db>, Prepared)> {
            let begin = $begin;
            if !clear_transcript {
                return Ok((begin(pool).await?, Prepared::default()));
            }
            let evals = store.evals_mode().enabled();
            loop {
                let prepared = prepare(store, session, evals).await?;
                let mut tx = begin(pool).await?;
                // In PG the row lock also fences event appends through their
                // session FK. SQLite's immediate transaction fences writers.
                if evals && !$guard.is_empty() {
                    sql::query($guard).bind(session).fetch_optional(&mut *tx).await?;
                }
                if $ready(&mut tx, session, Some(&prepared), evals).await? {
                    return Ok((tx, prepared));
                }
                tx.rollback().await?;
            }
        }

        pub(in crate::store) async fn $purge<'a>(
            store: &Store,
            pool: &'a $pool,
            select: &str,
            $( $arg: $ty ),+
        ) -> Result<(sqlx::Transaction<'a, $db>, Vec<String>, HashMap<String, Prepared>)> {
            let begin = $begin;
            let evals = store.evals_mode().enabled();
            loop {
                let unlocked = select.strip_suffix(" FOR UPDATE").unwrap_or(select);
                let sessions: Vec<String> = sql::query_scalar(unlocked)
                    $(.bind($arg))+
                    .fetch_all(pool).await?;
                let (prepared, kept) = prepare_candidates(store, sessions, evals).await?;
                let mut tx = begin(pool).await?;
                let mut candidates: Vec<String> = sql::query_scalar(select)
                    $(.bind($arg))+
                    .fetch_all(&mut *tx).await?;
                candidates.retain(|session| !kept.contains(session));
                let mut ready = true;
                for session in &candidates {
                    ready = $ready(&mut tx, session, prepared.get(session), evals).await?;
                    if !ready {
                        break;
                    }
                }
                if ready {
                    return Ok((tx, candidates, prepared));
                }
                tx.rollback().await?;
            }
        }
    };
}

pre_delete!(
    begin_clear_pg, begin_purge_pg, ready_pg, sqlx::Postgres, sqlx::PgPool, sql::begin,
    true, "SELECT id FROM sessions WHERE id = $1 FOR UPDATE", days: i32
);

async fn begin_sqlite(
    pool: &sqlx::SqlitePool,
) -> std::result::Result<sqlx::Transaction<'static, sqlx::Sqlite>, sqlx::Error> {
    sql::immediate(pool, "eval_sources::pre_delete").await
}

pre_delete!(
    begin_clear_sqlite, begin_purge_sqlite, ready_sqlite, sqlx::Sqlite, sqlx::SqlitePool, begin_sqlite,
    false, "", retention_ms: i64, now_ms: i64
);

/// Like the purge of all expired sessions, for one. `None` if its transcript cannot be read.
pub(in crate::store) async fn begin_purge_of(
    store: &Store,
    pool: &sqlx::SqlitePool,
    session: &str,
) -> Result<Option<(sqlx::Transaction<'static, sqlx::Sqlite>, Prepared)>> {
    let evals = store.evals_mode().enabled();
    loop {
        let candidates = vec![session.to_owned()];
        let (mut prepared, _) = prepare_candidates(store, candidates, evals).await?;
        let Some(prepared) = prepared.remove(session) else {
            return Ok(None);
        };
        let mut tx = begin_sqlite(pool).await?;
        if ready_sqlite(&mut tx, session, Some(&prepared), evals).await? {
            return Ok(Some((tx, prepared)));
        }
        tx.rollback().await?;
    }
}

impl Store {
    /// Hard-purge expired soft-deleted sessions. Their `prompt_dispatches`
    /// rows are deleted inside the same purge transaction for exactly the
    /// purged set, so no cross-statement snapshot can strand or drop them.
    pub async fn purge_deleted(&self, retention_days: i64) -> Result<u64> {
        // The actor of a deleted session may be in a ledger that is not here.
        if self.every_session_held().is_some() {
            return Ok(0);
        }
        self.settle_deleted_status().await?;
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
        // Also when nothing was purged now: an earlier release can have failed.
        self.release_fork_rows(None).await;
        Ok(purged)
    }

    /// End the status of deleted sessions that still say they work: rows
    /// deleted before the deletion recorded it, or a status written late.
    async fn settle_deleted_status(&self) -> Result<()> {
        macro_rules! settle {
            ($db:expr, $deleted:literal) => {
                sql::query(concat!(
                    "UPDATE sessions SET status = 'exited' WHERE ",
                    $deleted,
                    " IS NOT NULL AND status IN ('starting','running','busy')"
                ))
                .execute(&$db.pool)
                .await
                .context("settle the status of deleted sessions")?
                .rows_affected()
            };
        }
        let settled = match &self.backend {
            crate::store::StorageBackend::Postgres(db) => settle!(db, "deleted_at"),
            crate::store::StorageBackend::Sqlite(db) => settle!(db, "deleted_at_ms"),
        };
        if settled > 0 {
            tracing::info!(settled, "ended the status of deleted sessions");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_model::Status;

    async fn status(store: &Store, id: &str) -> String {
        let query = "SELECT status FROM sessions WHERE id = $1";
        match &store.backend {
            crate::store::StorageBackend::Postgres(db) => {
                sql::query_scalar(query).bind(id).fetch_one(&db.pool).await
            }
            crate::store::StorageBackend::Sqlite(db) => {
                sql::query_scalar(query).bind(id).fetch_one(&db.pool).await
            }
        }
        .unwrap()
    }

    /// A deleted session never stays at work, and nothing else changes.
    async fn a_deleted_session_has_ended_contract(store: &Store) {
        for (id, before, after) in [
            ("ended-starting", Status::Starting, "exited"),
            ("ended-running", Status::Running, "exited"),
            ("ended-busy", Status::Busy, "exited"),
            ("ended-crashed", Status::Crashed, "crashed"),
            ("ended-interrupted", Status::Interrupted, "interrupted"),
        ] {
            let session = crate::store::fixtures::session(id);
            store.insert_session(&session).await.unwrap();
            store.update_status(id, before).await.unwrap();
            store.delete_session(id).await.unwrap();
            assert_eq!(status(store, id).await, after, "{id}");
        }
        let live = crate::store::fixtures::session("ended-not");
        store.insert_session(&live).await.unwrap();
        store
            .update_status("ended-not", Status::Running)
            .await
            .unwrap();

        // A row deleted before the deletion recorded the end.
        store
            .update_status("ended-running", Status::Running)
            .await
            .unwrap();
        assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
        assert_eq!(status(store, "ended-running").await, "exited");
        assert_eq!(status(store, "ended-crashed").await, "crashed");
        assert_eq!(status(store, "ended-not").await, "running");
    }

    async fn check_on(url: &str) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        a_deleted_session_has_ended_contract(&store).await;
    }

    #[tokio::test]
    async fn a_deleted_session_has_ended() {
        check_on("sqlite::memory:").await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_a_deleted_session_has_ended() {
        let (_, url) = std::env::vars()
            .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
            .expect("the PostgreSQL gate names an isolated empty database");
        check_on(&url).await;
    }
}
