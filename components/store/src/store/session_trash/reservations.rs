//! Sessions that one operation of the library holds while they are still in the
//! main Store. The library decides the operation in its own ledger, so the
//! sessions answer first ("reserved") and learn the decision afterwards.
//!
//! A session held for the Trash carries its Trash mark already. Every guard
//! against new work reads that mark, so nothing starts between the answer and
//! the decision, also after a crash.
use anyhow::{Result, bail, ensure};

use super::{
    MovedWork, PostgresStorage, SqliteStorage, StartupFailureTrashCheck, StorageBackend, Store, sql,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Trash,
    Restore,
}

impl Direction {
    const fn code(self) -> &'static str {
        match self {
            Self::Trash => "trash",
            Self::Restore => "restore",
        }
    }

    fn parse(code: &str) -> Result<Self> {
        Ok(match code {
            "trash" => Self::Trash,
            "restore" => Self::Restore,
            other => bail!("unknown direction of a session reservation: {other}"),
        })
    }
}

/// What the sessions are held for.
pub enum Move<'a> {
    Trash {
        /// Child and the root it goes with.
        cascade: &'a [(String, String)],
        startup_failure: Option<&'a StartupFailureTrashCheck>,
    },
    Restore,
}

impl Move<'_> {
    const fn direction(&self) -> Direction {
        match self {
            Self::Trash { .. } => Direction::Trash,
            Self::Restore => Direction::Restore,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The library has made the move final.
    Final,
    Aborted,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reserve {
    Reserved,
    /// This session refuses, so none is reserved.
    Refused(String),
}

/// One operation that still holds sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub operation: String,
    pub direction: Direction,
    /// For the Trash also the time in the marks.
    pub at_ms: i64,
    pub sessions: Vec<String>,
}

fn collect(rows: Vec<(String, String, String, i64)>) -> Result<Vec<Reservation>> {
    let mut found: Vec<Reservation> = Vec::new();
    for (operation, session, direction, at_ms) in rows {
        let direction = Direction::parse(&direction)?;
        match found.last_mut() {
            Some(last) if last.operation == operation => {
                ensure!(
                    last.direction == direction && last.at_ms == at_ms,
                    "the reservation {operation} is not consistent"
                );
                last.sessions.push(session);
            }
            _ => found.push(Reservation {
                operation,
                direction,
                at_ms,
                sessions: vec![session],
            }),
        }
    }
    Ok(found)
}

impl Store {
    /// Hold all of these sessions for `operation`, or none. The caller has
    /// flushed its queued writes. A repeat while they are held changes nothing.
    ///
    /// # Errors
    /// When the Store fails, or the operation already holds something else.
    pub async fn reserve_sessions(
        &self,
        operation: &str,
        sessions: &[String],
        change: Move<'_>,
        now_ms: i64,
    ) -> Result<Reserve> {
        ensure!(!operation.is_empty(), "a reservation needs an operation");
        let mut sessions = sessions.to_vec();
        sessions.sort_unstable();
        sessions.dedup();
        let moved = self.moved_work(None, now_ms).await?;
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.reserve_sessions(operation, &sessions, &change, now_ms, &moved)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.reserve_sessions(operation, &sessions, &change, now_ms, &moved)
                    .await
            }
        }
    }

    /// End the hold of `operation` as the library decided. Repeating it changes
    /// nothing.
    ///
    /// Before a restore becomes final the caller has put aside the timers that
    /// came due in the Trash, in an earlier write. A crash in between then
    /// sends nothing.
    ///
    /// # Errors
    /// When the Store fails.
    pub async fn release_sessions(&self, operation: &str, decision: Decision) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.release_sessions(operation, decision).await,
            StorageBackend::Sqlite(db) => db.release_sessions(operation, decision).await,
        }
    }

    /// Every operation that still holds sessions.
    ///
    /// # Errors
    /// When the Store fails, or a row is not one of this version.
    pub async fn reserved_sessions(&self) -> Result<Vec<Reservation>> {
        const ALL: &str = "SELECT operation_id, session_id, direction, reserved_at_ms \
             FROM session_reservations ORDER BY operation_id, session_id";
        collect(match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(ALL).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(ALL).fetch_all(&db.pool).await?,
        })
    }
}

macro_rules! queries {
    ($backend:ty, $database:ty, $begin:literal, $lock:literal, $in_trash:literal) => {
        impl $backend {
            async fn reserve_sessions(
                &self,
                operation: &str,
                sessions: &[String],
                change: &Move<'_>,
                now_ms: i64,
                moved: &MovedWork,
            ) -> Result<Reserve> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "session_trash::reserve_sessions")
                        .await?;
                Self::lock_sessions(&mut tx, sessions).await?;
                if let Some(held) = Self::held_by(&mut tx, operation).await? {
                    ensure!(
                        held.sessions == sessions && held.direction == change.direction(),
                        "the operation {operation} already holds other sessions"
                    );
                    return Ok(Reserve::Reserved);
                }
                for id in sessions {
                    let held: bool = sql::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM session_reservations WHERE session_id = $1)",
                    )
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
                    if held {
                        return Ok(Reserve::Refused(id.clone()));
                    }
                }
                match change {
                    Move::Trash {
                        cascade,
                        startup_failure,
                    } => {
                        if let Some(id) =
                            Self::first_busy(&mut tx, sessions, now_ms, *startup_failure, moved)
                                .await?
                        {
                            return Ok(Reserve::Refused(id));
                        }
                        Self::write_trash_state(&mut tx, sessions, Some(now_ms), cascade).await?;
                    }
                    Move::Restore => {
                        for id in sessions {
                            let trashed: bool = sql::query_scalar($in_trash)
                                .bind(id)
                                .fetch_one(&mut *tx)
                                .await?;
                            if !trashed {
                                return Ok(Reserve::Refused(id.clone()));
                            }
                        }
                    }
                }
                for id in sessions {
                    sql::query(
                        "INSERT INTO session_reservations \
                         (session_id, operation_id, direction, reserved_at_ms) \
                         VALUES ($1, $2, $3, $4)",
                    )
                    .bind(id)
                    .bind(operation)
                    .bind(change.direction().code())
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                }
                sql::commit(tx).await?;
                Ok(Reserve::Reserved)
            }

            async fn release_sessions(&self, operation: &str, decision: Decision) -> Result<()> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "session_trash::release_sessions")
                        .await?;
                let Some(held) = Self::held_by(&mut tx, operation).await? else {
                    return Ok(());
                };
                // The sessions first, as everywhere. Another release may have
                // ended the hold meanwhile, and its sessions may have moved on.
                Self::lock_sessions(&mut tx, &held.sessions).await?;
                let Some(still) = Self::held_by(&mut tx, operation).await? else {
                    return Ok(());
                };
                ensure!(still == held, "the reservation {operation} changed");
                if matches!(
                    (held.direction, decision),
                    (Direction::Trash, Decision::Aborted) | (Direction::Restore, Decision::Final)
                ) {
                    Self::write_trash_state(&mut tx, &held.sessions, None, &[]).await?;
                }
                sql::query("DELETE FROM session_reservations WHERE operation_id = $1")
                    .bind(operation)
                    .execute(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(())
            }

            async fn lock_sessions(
                tx: &mut sqlx::Transaction<'_, $database>,
                sessions: &[String],
            ) -> Result<()> {
                for id in sessions {
                    let _: Option<String> = sql::query_scalar($lock)
                        .bind(id)
                        .fetch_optional(&mut **tx)
                        .await?;
                }
                Ok(())
            }

            async fn held_by(
                tx: &mut sqlx::Transaction<'_, $database>,
                operation: &str,
            ) -> Result<Option<Reservation>> {
                let rows = sql::query_as(
                    "SELECT operation_id, session_id, direction, reserved_at_ms \
                     FROM session_reservations WHERE operation_id = $1 ORDER BY session_id",
                )
                .bind(operation)
                .fetch_all(&mut **tx)
                .await?;
                Ok(collect(rows)?.pop())
            }
        }
    };
}
queries!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "SELECT id FROM sessions WHERE id = $1 FOR UPDATE",
    "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = $1 AND trashed_at_ms IS NOT NULL AND deleted_at IS NULL)"
);
queries!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "SELECT id FROM sessions WHERE id = $1",
    "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = $1 AND trashed_at_ms IS NOT NULL AND deleted_at_ms IS NULL)"
);
