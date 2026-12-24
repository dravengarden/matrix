//! Compact durable work-set projection: every session the `session_work`
//! view pins for eager restore, without decoding whole Call, workflow,
//! member or watch records at Controller admission.
use super::{StorageBackend, Store, sql};
use anyhow::Result;
use std::collections::HashSet;

impl Store {
    /// Every durable operation that may need history before a new user touch.
    /// Elapsed waiting approvals expire first (under canonical sorted session
    /// locks) so they never pin a session.
    pub async fn load_restore_recovery_pins(&self) -> Result<HashSet<String>> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        if !self.calls_have_moved().await? {
            self.expire_approvals(now_ms).await?;
        }
        let query = crate::store::session_work::RESTORE_PINS;
        let ids: Vec<String> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_scalar(query).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_scalar(query).fetch_all(&db.pool).await?,
        };
        // Afterwards, so that a move in between is seen on both sides.
        let moved = self.moved_work(None, now_ms).await?;
        let moved = moved.rows.into_iter().filter(|row| row.pins_restore);
        Ok(ids
            .into_iter()
            .chain(moved.map(|row| row.session_id))
            .collect())
    }
}
