//! The rows that a session leaves behind when it goes to an actor in the Home
//! ledger. While the main Store has a mark of the move, triggers refuse every
//! change of them, whoever writes and whatever release runs. One statement that
//! nobody thought of therefore fails, and does not write into a queue that
//! nobody reads.
//!
//! Fenced is what only the owner of the queue may change. The Hub goes on
//! writing everything else about the session: its worker, its transcript, its
//! place and the evidence of its prompts. No setting is fenced either. The Hub
//! still notes there how a worker stopped, and the way back writes them anew.
use anyhow::{Context as _, Result, ensure};
use sqlx::SqliteConnection;

use super::sql;

/// The key of the mark in `settings`; the session ID follows.
pub(in crate::store) const MARK: &str = "session_ledger:session:";

/// What the triggers say. The writer of the Hub looks for it.
const REFUSAL: &str = "this session has left the main Store";

/// The columns of `sessions` that only the owner of the queue changes.
pub(in crate::store) const COLUMNS: [&str; 4] = ["queue", "drafts", "title", "config_preferences"];

/// Tables with rows of a session that the owner of its queue decides about. A
/// row that is there may go, because all of them were settled before the move.
pub(in crate::store) const TABLES: [&str; 2] = ["session_draft_transfers", "scheduled_wakeups"];

/// Whether this write failed because its session has left the main Store.
#[must_use]
pub fn is_fenced_session_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(cause.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::Database(db))
            if db.message().contains(REFUSAL))
    })
}

/// Create the triggers. They do nothing for a session without a mark. Call this
/// in the transaction that writes the first mark of a move.
///
/// # Errors
/// When the database refuses a trigger.
pub async fn install(db: &mut SqliteConnection) -> Result<()> {
    let create = |name: &str, on: &str, id: &str, also: &str| {
        format!(
            "CREATE TRIGGER IF NOT EXISTS {name}_session_moved BEFORE {on} \
             WHEN {also}EXISTS (SELECT 1 FROM settings WHERE key = '{MARK}' || {id}) \
             BEGIN SELECT RAISE(ABORT, '{REFUSAL}'); END"
        )
    };
    let changed = COLUMNS.map(|column| format!("NEW.{column} IS NOT OLD.{column}"));
    let mut triggers = vec![
        create(
            "sessions_update",
            &format!("UPDATE OF {} ON sessions", COLUMNS.join(", ")),
            "OLD.id",
            &format!("({}) AND ", changed.join(" OR ")),
        ),
        create("sessions_delete", "DELETE ON sessions", "OLD.id", ""),
    ];
    for table in TABLES {
        for change in ["INSERT", "UPDATE"] {
            let name = format!("{table}_{}", change.to_lowercase());
            let on = format!("{change} ON {table}");
            triggers.push(create(&name, &on, "NEW.session_id", ""));
        }
    }
    for trigger in triggers {
        sql::query(&trigger)
            .execute(&mut *db)
            .await
            .context("fence the rows of moved sessions")?;
    }
    Ok(())
}

/// Take the fence of one session away. Only for the transaction that writes its
/// rows anew, or removes them, and no other writer sees it: put the fence back
/// with [`close`] before the commit, unless the session is gone.
///
/// # Errors
/// When the session has no fence.
pub async fn open(db: &mut SqliteConnection, session: &str) -> Result<String> {
    let mark = sql::query_scalar("DELETE FROM settings WHERE key = $1 RETURNING value")
        .bind(format!("{MARK}{session}"))
        .fetch_optional(db)
        .await
        .context("open the fence of a session")?;
    mark.context("this session has no fence")
}

/// Put back the fence that [`open`] took away.
///
/// # Errors
/// When the session has another one.
pub async fn close(db: &mut SqliteConnection, session: &str, mark: &str) -> Result<()> {
    let put =
        sql::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(format!("{MARK}{session}"))
            .bind(mark)
            .execute(db)
            .await
            .context("close the fence of a session")?;
    ensure!(put.rows_affected() == 1, "this session has another fence");
    Ok(())
}

#[cfg(test)]
#[path = "session_fence_tests.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
impl super::Store {
    /// Fence a session as a move does.
    pub async fn fence_session_for_test(&self, session: &str) -> Result<()> {
        let super::StorageBackend::Sqlite(db) = &self.backend else {
            anyhow::bail!("only a SQLite Store has a fence")
        };
        let mut tx = sql::begin(&db.pool).await?;
        install(&mut tx).await?;
        close(&mut tx, session, "{}").await?;
        sql::commit(tx).await?;
        Ok(())
    }
}
