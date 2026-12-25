//! Somebody took a change of the agent back, and the messages are with the actors
//! of the two sessions. What is left for the main Store is written at once.
use anyhow::{Context as _, Result, bail};

use super::{StorageBackend, Store};
use crate::{model::settings_keys::SESSION_CONTINUED_FROM_PREFIX, store::observed_sql as sql};

impl Store {
    /// Write the receipt of `session`, which continues no other session from now on.
    /// False: the receipt is not `expected` any more, and nothing was written. It can
    /// be repeated when nobody knows whether it was written.
    ///
    /// # Errors
    /// When the Store fails. Only SQLite has sessions with actors.
    pub async fn take_back_continuation(
        &self,
        session: &str,
        key: &str,
        expected: &serde_json::Value,
        receipt: &serde_json::Value,
    ) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("no session has an actor in this Store");
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut tx = sql::immediate(&db.pool, "session_lineage::take_back_continuation").await?;
        let query = "UPDATE settings SET revision = revision + 1, value = ?1, updated_at_ms = ?2
             WHERE key = ?3 AND value = ?4";
        let written = sql::query(query)
            .bind(receipt)
            .bind(now_ms)
            .bind(key)
            .bind(expected)
            .execute(&mut *tx)
            .await
            .context("write the receipt of a change that was taken back")?;
        if written.rows_affected() != 1 {
            let query = "SELECT count(*) FROM settings WHERE key = ?1 AND value = ?2";
            let there: i64 = sql::query_scalar(query)
                .bind(key)
                .bind(receipt)
                .fetch_one(&mut *tx)
                .await
                .context("read the receipt of a change that was taken back")?;
            sql::rollback(tx).await?;
            return Ok(there == 1);
        }
        sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = ?1")
            .bind(session)
            .execute(&mut *tx)
            .await
            .context("delete the lineage of a change that was taken back")?;
        sql::query("DELETE FROM settings WHERE key = ?1")
            .bind(format!("{SESSION_CONTINUED_FROM_PREFIX}{session}"))
            .execute(&mut *tx)
            .await
            .context("delete the mark of a change that was taken back")?;
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        crate::store::preferences::faults::hit("after the receipt was written")?;
        Ok(true)
    }
}
