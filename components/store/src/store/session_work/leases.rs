//! Leases of work that is recorded outside this database, such as a run of an
//! automation. They hold the session like any other row of `session_work`.
use anyhow::{Context as _, Result};

use crate::store::session_fence::HAS_LEFT;
use crate::store::{StorageBackend, Store, sql};

macro_rules! both {
    ($store:expr, $db:ident, $begin:ident, $deleted:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => {
                let ($begin, $deleted) = ("BEGIN", "deleted_at");
                $body
            }
            StorageBackend::Sqlite($db) => {
                let ($begin, $deleted) = ("BEGIN IMMEDIATE", "deleted_at_ms");
                $body
            }
        }
    };
}

const TAKE: &str = "INSERT INTO session_work_leases (session_id, work_kind, work_id) \
    SELECT id, CAST($2 AS TEXT), CAST($3 AS TEXT) FROM sessions WHERE id = $1";
const AGAIN: &str = "ON CONFLICT (session_id, work_kind, work_id) DO NOTHING";

impl Store {
    /// Hold a session for new work, before that work starts. `false` if the
    /// session is gone, in the Trash or has moved to an actor. Trash locks the same row, so one of
    /// the two sees the other.
    pub async fn take_work_lease(&self, session: &str, kind: &str, work: &str) -> Result<bool> {
        both!(self, db, begin, deleted, {
            let mut tx = sql::labeled_begin(&db.pool, begin, "session_work::take_lease").await?;
            let lock = if begin == "BEGIN" { " FOR UPDATE" } else { "" };
            let open: Option<String> = sql::query_scalar(&format!(
                "SELECT id FROM sessions WHERE id = $1 AND trashed_at_ms IS NULL \
                 AND {deleted} IS NULL{lock}"
            ))
            .bind(session)
            .fetch_optional(&mut *tx)
            .await?;
            if open.is_none() {
                sql::rollback(tx).await?;
                return Ok(false);
            }
            let left: bool = sql::query_scalar(HAS_LEFT)
                .bind(session)
                .fetch_one(&mut *tx)
                .await?;
            if left {
                sql::rollback(tx).await?;
                return Ok(false);
            }
            sql::query(&format!("{TAKE} {AGAIN}"))
                .bind(session)
                .bind(kind)
                .bind(work)
                .execute(&mut *tx)
                .await
                .context("take a work lease")?;
            sql::commit(tx).await?;
            Ok(true)
        })
    }

    /// The work has ended.
    pub async fn end_work_lease(&self, session: &str, kind: &str, work: &str) -> Result<()> {
        both!(self, db, _begin, _deleted, {
            sql::query(
                "DELETE FROM session_work_leases \
                 WHERE session_id = $1 AND work_kind = $2 AND work_id = $3",
            )
            .bind(session)
            .bind(kind)
            .bind(work)
            .execute(&db.pool)
            .await
            .context("end a work lease")?;
            Ok(())
        })
    }

    /// Make the leases of one kind match its unfinished work, given as pairs of
    /// session and work. For the start of its owner: a crash can leave a lease
    /// behind, and a restored copy of this database can lack one. A session in
    /// the Trash is held too, because its work did start.
    pub async fn reset_work_leases(&self, kind: &str, work: &[(String, String)]) -> Result<()> {
        both!(self, db, begin, _deleted, {
            let mut tx = sql::labeled_begin(&db.pool, begin, "session_work::reset_leases").await?;
            sql::query("DELETE FROM session_work_leases WHERE work_kind = $1")
                .bind(kind)
                .execute(&mut *tx)
                .await?;
            for (session, work) in work {
                sql::query(&format!("{TAKE} {AGAIN}"))
                    .bind(session)
                    .bind(kind)
                    .bind(work)
                    .execute(&mut *tx)
                    .await?;
            }
            sql::commit(tx).await?;
            Ok(())
        })
    }
}
