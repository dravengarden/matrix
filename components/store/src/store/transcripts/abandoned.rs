//! A moved session that stays broken, and whose owner deletes it all the same.
//!
//! The confirmation is noted in the main Store before the deletion. Once the
//! retention has passed, the purge asks for it when it cannot read the
//! transcript either. It counts for that one deletion: a start forgets the
//! confirmations of sessions that are still there.
//!
//! Only a restart reads a held session anew. So each hold is noted too, and the
//! next start takes the notes: a session that is held again stays broken.

use std::collections::HashSet;

use anyhow::{Context as _, Result, ensure};

use super::{StorageBackend, Store, has_transcripts, sql};

fn abandoned_key(session_id: &str) -> String {
    format!("transcript_ledger:abandoned:{session_id}")
}

fn held_key(session_id: &str) -> String {
    format!("transcript_ledger:held:{session_id}")
}

impl Store {
    /// The output of the session is held until a start reads it anew.
    ///
    /// # Errors
    /// When the main Store cannot be written.
    pub async fn note_held(&self, session_id: &str) -> Result<()> {
        self.note(&held_key(session_id)).await
    }

    /// The sessions that were held when the last Controller stopped. Their
    /// notes go, so ask once, at start.
    ///
    /// # Errors
    /// When the main Store cannot be written.
    pub async fn take_held_notes(&self) -> Result<HashSet<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(HashSet::new());
        };
        let prefix = held_key("");
        let keys: Vec<String> = sql::query_scalar(
            "DELETE FROM settings WHERE substr(key, 1, length($1)) = $1 RETURNING key",
        )
        .bind(&prefix)
        .fetch_all(&db.pool)
        .await
        .context("take the notes of held sessions")?;
        let keys = keys.into_iter();
        Ok(keys.map(|key| key[prefix.len()..].to_owned()).collect())
    }

    async fn note(&self, key: &str) -> Result<()> {
        let db = self.transcript_source()?;
        sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) VALUES ($1, 'true', $2) \
             ON CONFLICT(key) DO UPDATE SET updated_at_ms = excluded.updated_at_ms",
        )
        .bind(key)
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&db.pool)
        .await
        .context("note the state of a broken session")?;
        Ok(())
    }

    /// Whether the ledger can be read as such, whatever is wrong with one of
    /// its sessions. While it cannot, nobody can tell which session is broken.
    ///
    /// # Errors
    /// When it cannot be read or keeps no transcripts.
    pub async fn ledger_answers(&self) -> Result<()> {
        let home = self.transcripts.0.get();
        let home = home.context("the ledger is not located")?;
        let mut tx = sql::begin(&home.pool).await.context("open the ledger")?;
        ensure!(
            has_transcripts(&mut tx).await?,
            "this ledger keeps no transcripts"
        );
        sql::query("SELECT count(*) FROM core_transcript_sessions")
            .execute(&mut *tx)
            .await
            .context("read the ledger")?;
        Ok(())
    }

    /// The owner accepts that whatever cannot be read of the session is lost.
    ///
    /// # Errors
    /// When the main Store cannot be written.
    pub async fn note_abandoned(&self, session_id: &str) -> Result<()> {
        self.note(&abandoned_key(session_id)).await
    }

    /// Forget the confirmation for a session that is still there, or for all
    /// such sessions.
    ///
    /// # Errors
    /// When the main Store cannot be written.
    pub async fn keep_after_all(&self, session_id: Option<&str>) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        sql::query(
            "DELETE FROM settings WHERE key IN ( \
                 SELECT $1 || id FROM sessions \
                 WHERE deleted_at_ms IS NULL AND ($2 IS NULL OR id = $2))",
        )
        .bind(abandoned_key(""))
        .bind(session_id)
        .execute(&db.pool)
        .await
        .context("forget that a broken session was given up")?;
        Ok(())
    }

    pub(in crate::store) async fn is_abandoned(&self, session_id: &str) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(false);
        };
        sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1)")
            .bind(abandoned_key(session_id))
            .fetch_one(&db.pool)
            .await
            .context("ask whether a broken session is given up")
    }
}
