use anyhow::Result;

use super::{Store, sql};

impl Store {
    /// The message IDs in the transcript of the main Store, oldest first.
    pub async fn message_ids_for_test(&self, session: &str) -> Result<Vec<(String, i64)>> {
        let db = self.session_source()?;
        let ids = sql::query_as(
            "SELECT json_extract(payload,'$.cmid'), min(created_at_ms) FROM events
             WHERE session_id=$1 AND json_extract(payload,'$.cmid') IS NOT NULL
             GROUP BY 1 ORDER BY min(seq)",
        );
        Ok(ids.bind(session).fetch_all(&db.pool).await?)
    }
}
