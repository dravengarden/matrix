//! What a session in the main Store has answered to each draft that the library
//! moves into it or out of it. The answer is written in the transaction that
//! changes the drafts. The rule is not known here: the caller brings it.
use super::{Context, QueuedMessage, Result, StorageBackend, Store, ensure, sql, strip_nul};

/// What the rule needs to know about the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// The stored answer, as JSON. None if the session never heard of the
    /// transfer.
    pub record: Option<String>,
    /// In the Trash, deleted, or gone.
    pub trashed: bool,
    /// Held for an operation of the library.
    pub reserved: bool,
}

/// What to write.
pub struct Answered<T> {
    pub record: Option<String>,
    pub ended: bool,
    /// The queue and the drafts after the move.
    pub lists: Option<(Vec<QueuedMessage>, Vec<QueuedMessage>)>,
    pub reply: T,
}

/// A transfer that the library has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTransfer {
    pub session: String,
    pub transfer: String,
    pub record: String,
}

macro_rules! answer_tx {
    ($db:expr, $begin:literal, $trashed:literal, $session:expr, $transfer:expr, $decide:expr, $now:expr, $dialect:ident) => {{
        let mut tx = sql::labeled_begin(&$db.pool, $begin, "draft_documents::answer").await?;
        // Locks the session on PostgreSQL.
        let found: Option<bool> = sql::query_scalar($trashed)
            .bind($session)
            .fetch_optional(&mut *tx)
            .await?;
        let stored: Option<(String, String)> = sql::query_as(
            "SELECT session_id, record FROM session_draft_transfers WHERE transfer_id = $1",
        )
        .bind($transfer)
        .fetch_optional(&mut *tx)
        .await?;
        let record = match stored {
            Some((session, record)) => {
                ensure!(session == $session, "another session has this transfer");
                Some(record)
            }
            None => None,
        };
        let reserved = sql::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM session_reservations WHERE session_id = $1)",
        )
        .bind($session)
        .fetch_one(&mut *tx)
        .await?;
        let before = record.clone();
        let Answered {
            record,
            ended,
            lists,
            reply,
        } = $decide(Known {
            record,
            trashed: found.unwrap_or(true),
            reserved,
        })?;
        let new = record != before;
        if let Some((queue, drafts)) = &lists {
            ensure!(new, "a draft moves only with a new answer");
            update_session_pending_tx!(tx, $session, queue, drafts, $now, $dialect);
        }
        // A session that is gone keeps nothing. It cannot take a draft either.
        if found.is_some()
            && new
            && let Some(record) = record
        {
            sql::query(
                "INSERT INTO session_draft_transfers \
                 (transfer_id, session_id, record, answered_at_ms, ended_at_ms) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (transfer_id) \
                 DO UPDATE SET record = excluded.record, ended_at_ms = excluded.ended_at_ms",
            )
            .bind($transfer)
            .bind($session)
            .bind(record)
            .bind($now)
            .bind(ended.then_some($now))
            .execute(&mut *tx)
            .await?;
        }
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        if new {
            crate::store::preferences::faults::hit("after the answer")?;
        }
        reply
    }};
}

impl Store {
    /// Let `decide` answer a transfer, and write what it says in the same
    /// transaction. After an error the answer may be written all the same: ask
    /// again before anything else is done with the drafts.
    ///
    /// # Errors
    /// When the Store or `decide` fails.
    pub async fn answer_draft_transfer<T: Send>(
        &self,
        session: &str,
        transfer: &str,
        decide: impl FnOnce(Known) -> Result<Answered<T>> + Send,
    ) -> Result<T> {
        let now = chrono::Utc::now().timestamp_millis();
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => answer_tx!(
                db,
                "BEGIN",
                "SELECT trashed_at_ms IS NOT NULL OR deleted_at IS NOT NULL FROM sessions WHERE id = $1 FOR UPDATE",
                session,
                transfer,
                decide,
                now,
                postgres
            ),
            StorageBackend::Sqlite(db) => answer_tx!(
                db,
                "BEGIN IMMEDIATE",
                "SELECT trashed_at_ms IS NOT NULL OR deleted_at_ms IS NOT NULL FROM sessions WHERE id = $1",
                session,
                transfer,
                decide,
                now,
                sqlite
            ),
        })
    }

    /// Every transfer that a session has answered and the library has not ended.
    /// Without the table there never was one.
    ///
    /// # Errors
    /// When the Store fails.
    pub async fn open_draft_transfers(&self) -> Result<Vec<OpenTransfer>> {
        const OPEN: &str = "SELECT session_id, transfer_id, record FROM session_draft_transfers \
             WHERE ended_at_ms IS NULL ORDER BY session_id, transfer_id";
        const ON_POSTGRES: &str = "SELECT to_regclass('session_draft_transfers') IS NOT NULL";
        const ON_SQLITE: &str = "SELECT EXISTS (SELECT 1 FROM sqlite_schema \
             WHERE type = 'table' AND name = 'session_draft_transfers')";
        let rows: Vec<(String, String, String)> = match &self.backend {
            StorageBackend::Postgres(db) => {
                if !sql::query_scalar(ON_POSTGRES).fetch_one(&db.pool).await? {
                    return Ok(Vec::new());
                }
                sql::query_as(OPEN).fetch_all(&db.pool).await?
            }
            StorageBackend::Sqlite(db) => {
                if !sql::query_scalar(ON_SQLITE).fetch_one(&db.pool).await? {
                    return Ok(Vec::new());
                }
                sql::query_as(OPEN).fetch_all(&db.pool).await?
            }
        };
        let open = |(session, transfer, record)| OpenTransfer {
            session,
            transfer,
            record,
        };
        Ok(rows.into_iter().map(open).collect())
    }
}
