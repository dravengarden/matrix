//! A Clear of a session whose rows the ledger keeps.
//!
//! The main Store commits a Clear with everything that belongs to it, and in the
//! same commit notes where the new conversation begins. The ledger follows, and
//! then the note goes. Until then readers see nothing from before the note, so a
//! crash in between shows no old rows. The store queue finishes a noted Clear
//! before it writes any later row of the session, also after a restart.

use anyhow::{Context as _, Result, ensure};

use super::{StorageBackend, Store, has_moved, sql};

/// A private key beside the mark of the session.
pub(super) fn clear_key(session_id: &str) -> String {
    format!("transcript_ledger:clear:{session_id}")
}

/// Note the Clear in its transaction. Does nothing for rows in the main Store.
pub(in crate::store) async fn note_clear(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    if !has_moved(tx, session_id).await? {
        return Ok(());
    }
    // Everything before a Clear is stored and applied, so this is also where the
    // ledger ends.
    let noted = sql::query(
        "INSERT INTO settings(key, value, updated_at_ms) \
         SELECT $1, CAST(next_seq AS TEXT), $3 FROM sessions \
         WHERE id = $2 AND next_seq IS NOT NULL \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, \
         updated_at_ms = excluded.updated_at_ms",
    )
    .bind(clear_key(session_id))
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .context("note the Clear of a moved session")?;
    ensure!(noted.rows_affected() == 1, "the session has no position");
    Ok(())
}

impl Store {
    /// Where the conversation begins that the ledger still has to clear for.
    pub async fn pending_clear(&self, session_id: &str) -> Result<Option<u64>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(None);
        };
        let noted: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(clear_key(session_id))
            .fetch_optional(&db.pool)
            .await
            .context("ask for a pending Clear")?;
        noted
            .map(|from| from.parse().context("read a pending Clear"))
            .transpose()
    }

    /// The sessions with a [`Self::pending_clear`].
    pub async fn pending_clears(&self) -> Result<Vec<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        sql::query_scalar(
            "SELECT s.id FROM sessions s JOIN settings n ON n.key = $1 || s.id \
             WHERE s.deleted_at_ms IS NULL",
        )
        .bind(clear_key(""))
        .fetch_all(&db.pool)
        .await
        .context("list the pending Clears")
    }

    /// The ledger has cleared what is before `from`.
    pub async fn finish_clear(&self, session_id: &str, from: u64) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        sql::query("DELETE FROM settings WHERE key = $1 AND value = $2")
            .bind(clear_key(session_id))
            .bind(from.to_string())
            .execute(&db.pool)
            .await
            .context("finish a Clear")?;
        Ok(())
    }
}
