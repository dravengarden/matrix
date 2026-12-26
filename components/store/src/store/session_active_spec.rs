//! Durable session-to-spec pins, shared by all clients of a session.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};

impl Store {
    pub async fn get_session_active_spec(&self, session_id: &str) -> Result<Option<String>> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.get_session_active_spec(session_id).await,
            StorageBackend::Sqlite(db) => db.get_session_active_spec(session_id).await,
        }
    }

    /// Replace the session's pin, or remove it to resume automatic discovery.
    pub async fn set_session_active_spec(
        &self,
        session_id: &str,
        active_spec_id: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.set_session_active_spec(session_id, active_spec_id, now_ms)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.set_session_active_spec(session_id, active_spec_id, now_ms)
                    .await
            }
        }
    }
}

macro_rules! implementation {
    ($backend:ty) => {
        impl $backend {
            async fn get_session_active_spec(&self, session_id: &str) -> Result<Option<String>> {
                sql::query_scalar(
                    "SELECT active_spec_id FROM session_active_spec WHERE session_id = $1",
                )
                .bind(session_id)
                .fetch_optional(&self.pool)
                .await
                .context("read session active spec")
            }

            async fn set_session_active_spec(
                &self,
                session_id: &str,
                active_spec_id: Option<&str>,
                now_ms: i64,
            ) -> Result<()> {
                match active_spec_id {
                    Some(spec_id) => sql::query(
                        "INSERT INTO session_active_spec (session_id, active_spec_id, updated_at_ms) \
                         VALUES ($1, $2, $3) ON CONFLICT (session_id) DO UPDATE SET \
                         active_spec_id = excluded.active_spec_id, updated_at_ms = excluded.updated_at_ms",
                    )
                    .bind(session_id)
                    .bind(spec_id)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await,
                    None => sql::query("DELETE FROM session_active_spec WHERE session_id = $1")
                        .bind(session_id)
                        .execute(&self.pool)
                        .await,
                }
                .context("write session active spec")?;
                Ok(())
            }
        }
    };
}

implementation!(PostgresStorage);
implementation!(SqliteStorage);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TestPool;

    async fn assert_pin_contract(url: &str) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let now = 1_797_000_000_000;
        assert_eq!(store.get_session_active_spec("sess-a").await.unwrap(), None);
        store
            .set_session_active_spec("sess-a", None, now)
            .await
            .unwrap();
        store
            .set_session_active_spec("sess-a", Some("chg-ab12cd"), now)
            .await
            .unwrap();
        store
            .set_session_active_spec("sess-b", Some("chg-ab12cd"), now)
            .await
            .unwrap();
        assert_eq!(
            store
                .get_session_active_spec("sess-a")
                .await
                .unwrap()
                .as_deref(),
            Some("chg-ab12cd")
        );
        store
            .set_session_active_spec("sess-a", Some("chg-ef34gh"), now + 1)
            .await
            .unwrap();
        assert_eq!(
            store
                .get_session_active_spec("sess-a")
                .await
                .unwrap()
                .as_deref(),
            Some("chg-ef34gh")
        );
        let query = "SELECT updated_at_ms FROM session_active_spec WHERE session_id = $1";
        let updated_at_ms: i64 = match store.test_pool() {
            TestPool::Postgres(pool) => sql::query_scalar(query)
                .bind("sess-a")
                .fetch_one(pool)
                .await
                .unwrap(),
            TestPool::Sqlite(pool) => sql::query_scalar(query)
                .bind("sess-a")
                .fetch_one(pool)
                .await
                .unwrap(),
        };
        assert_eq!(updated_at_ms, now + 1);
        // Clearing a pin is idempotent and never affects another session.
        store
            .set_session_active_spec("sess-a", None, now + 2)
            .await
            .unwrap();
        store
            .set_session_active_spec("sess-a", None, now + 2)
            .await
            .unwrap();
        drop(store);
        let store = Store::connect(url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        assert_eq!(store.get_session_active_spec("sess-a").await.unwrap(), None);
        assert_eq!(
            store
                .get_session_active_spec("sess-b")
                .await
                .unwrap()
                .as_deref(),
            Some("chg-ab12cd")
        );
    }

    #[tokio::test]
    async fn sqlite_session_active_spec_contract() {
        let root = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}",
            root.path().join("sessions.sqlite3").display()
        );
        assert_pin_contract(&url).await;
    }
}
