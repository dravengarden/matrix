//! The ledger's half of a purge.
//!
//! The main Store purges a session first, and notes that in the same commit
//! (`session_purges`). Only with this note do the rows in the ledger go: a
//! session can also be missing because the main Store is an older copy. Last go
//! the marks in the main Store, so a pass that a crash stopped is repeated.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};

use super::{Home, StorageBackend, Store, forks::ForkRows, has_transcripts, sql};

/// Everything that the main Store notes about sessions in the ledger, as
/// `transcript_ledger:<what>:<session>`.
const NOTES: &str = "transcript_ledger:";

impl Store {
    /// Whether a session is marked as moved to the ledger, also one that was
    /// purged since.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn marks_moved_sessions(&self) -> Result<bool> {
        Ok(!self.transcript_marks().await?.is_empty())
    }

    /// The notes of each session.
    async fn ledger_notes(&self) -> Result<BTreeMap<String, Vec<String>>> {
        let mut notes = BTreeMap::<String, Vec<String>>::new();
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(notes);
        };
        let keys: Vec<String> =
            sql::query_scalar("SELECT key FROM settings WHERE substr(key, 1, length($1)) = $1")
                .bind(NOTES)
                .fetch_all(&db.pool)
                .await
                .context("list the notes about moved transcripts")?;
        for key in keys {
            if let Some((_, id)) = key[NOTES.len()..].split_once(':') {
                notes.entry(id.to_owned()).or_default().push(key);
            }
        }
        Ok(notes)
    }

    /// Delete the transcripts of purged sessions from the ledger. The rows that
    /// a fork shows stay as long as the fork. Call it after each purge.
    /// Repeating it does no harm. Returns how many transcripts are gone.
    ///
    /// # Errors
    /// When either database cannot be read or written. The next call goes on.
    pub async fn forget_purged_transcripts(&self) -> Result<usize> {
        let Some(home) = self.transcripts.0.get() else {
            return Ok(0);
        };
        let Some(ledger) = home.forks.ledger.get() else {
            return Ok(0);
        };
        let notes = self.ledger_notes().await?;
        let mut sessions = home.sessions().await?;
        sessions.extend(notes.keys().cloned());
        let missing = self
            .missing_sessions(sessions.into_iter().collect())
            .await?;
        if !missing.unknown.is_empty() {
            tracing::warn!(
                sessions = missing.unknown.len(),
                "the ledger has transcripts of sessions that are missing without a purge; they stay"
            );
        }
        let mut forgotten = 0;
        for id in missing.purged {
            let gone = self.forget_transcript(home, ledger.as_ref(), &id).await?;
            if gone {
                self.forget_notes(notes.get(&id)).await?;
                forgotten += 1;
            }
        }
        Ok(forgotten)
    }

    /// `true` when neither the ledger nor a fork has anything of the session.
    async fn forget_transcript(
        &self,
        home: &Home,
        ledger: &dyn ForkRows,
        id: &str,
    ) -> Result<bool> {
        // A fork of a fork can still ask for rows of this session.
        let _changing = home.forks.changing.lock().await;
        let shown = self.shown_by(id).await?;
        let (kept, held) = home.kept_of(id).await?;
        if kept && let Some(fork) = shown.iter().find(|fork| !held.contains(*fork)) {
            tracing::warn!(
                session_id = id,
                fork,
                "a purged transcript stays: the ledger does not hold the rows of its fork"
            );
            return Ok(false);
        }
        if kept {
            ledger.forget(id.to_owned()).await?;
        }
        Ok(shown.is_empty() && !home.kept_of(id).await?.0)
    }

    /// The forks that show rows of the session out of the ledger.
    async fn shown_by(&self, id: &str) -> Result<Vec<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        if !self.transcript_marked(id).await? {
            return Ok(Vec::new());
        }
        sql::query_scalar(
            "SELECT DISTINCT child_session_id FROM session_lineage_edges \
             WHERE parent_session_id = $1 AND before_seq > 0 AND segment_id IS NULL \
             AND NOT display_detached AND child_session_id IN (SELECT id FROM sessions)",
        )
        .bind(id)
        .fetch_all(&db.pool)
        .await
        .context("list the forks of a purged session")
    }

    async fn forget_notes(&self, keys: Option<&Vec<String>>) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        for key in keys.into_iter().flatten() {
            sql::query("DELETE FROM settings WHERE key = $1")
                .bind(key)
                .execute(&db.pool)
                .await
                .context("forget the notes about a purged transcript")?;
        }
        Ok(())
    }
}

impl Home {
    /// Every session of the ledger, also one that is only partly copied.
    async fn sessions(&self) -> Result<BTreeSet<String>> {
        let mut tx = sql::begin(&self.pool).await.context("open the ledger")?;
        if !has_transcripts(&mut tx).await? {
            return Ok(BTreeSet::new());
        }
        let sessions: Vec<String> =
            sql::query_scalar("SELECT session_id FROM core_transcript_sessions")
                .fetch_all(&mut *tx)
                .await
                .context("list the transcripts in the ledger")?;
        Ok(sessions.into_iter().collect())
    }

    /// Whether the ledger has the session, and the forks it holds rows for.
    async fn kept_of(&self, id: &str) -> Result<(bool, BTreeSet<String>)> {
        let mut tx = sql::begin(&self.pool).await.context("open the ledger")?;
        if !has_transcripts(&mut tx).await? {
            return Ok((false, BTreeSet::new()));
        }
        let kept = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM core_transcript_sessions WHERE session_id = $1)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .context("look for a purged transcript")?;
        let held: Vec<String> =
            sql::query_scalar("SELECT fork_id FROM core_transcript_forks WHERE session_id = $1")
                .bind(id)
                .fetch_all(&mut *tx)
                .await
                .context("list the rows held for forks")?;
        Ok((kept, held.into_iter().collect()))
    }
}
