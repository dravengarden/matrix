//! Device binding accompanies a credential; it never grants account authority.

use crate::store::observed_sql as sql;
use anyhow::Result;

use super::{SqliteStorage, StorageBackend, Store};

impl Store {
    /// Resolve the sign-in file before accessing any of its rows. It can be
    /// separate from the main Store or unavailable after a failed move.
    pub(in crate::store) fn sqlite_auth(&self) -> Result<&SqliteStorage> {
        let StorageBackend::Sqlite(db) = self.auth_rows()? else {
            unreachable!("a Store is built on SQLite only");
        };
        Ok(db)
    }

    pub async fn browser_device_key(
        &self,
        cookie: &str,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<Option<String>> {
        let db = self.sqlite_auth()?;
        Ok(sql::query_scalar(
            "SELECT public_key FROM browser_device_bindings \
                     WHERE cookie_name = $1 AND token_hash = $2 AND expires_at_ms > $3",
        )
        .bind(cookie)
        .bind(token_hash)
        .bind(now_ms)
        .fetch_optional(&db.pool)
        .await?)
    }

    pub async fn bind_browser_device(
        &self,
        cookie: &str,
        token_hash: &str,
        public_key: &str,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<()> {
        let db = self.sqlite_auth()?;
        let mut tx = sql::begin(&db.pool).await?;
        sql::query("DELETE FROM browser_device_bindings WHERE expires_at_ms <= $1")
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        // A credential can never be rebound to a different device.
        sql::query(
            "INSERT INTO browser_device_bindings \
                     (cookie_name, token_hash, public_key, expires_at_ms) \
                     VALUES ($1, $2, $3, $4)",
        )
        .bind(cookie)
        .bind(token_hash)
        .bind(public_key)
        .bind(expires_at_ms)
        .execute(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn binding_contract(store: &Store) {
        store.migrate().await.unwrap();
        store
            .bind_browser_device("cowboy_user", "expired", "key-old", 50, 150)
            .await
            .unwrap();
        store
            .bind_browser_device("cowboy_user", "token", "key-a", 100, 500)
            .await
            .unwrap();
        assert_eq!(
            store
                .browser_device_key("cowboy_user", "token", 499)
                .await
                .unwrap()
                .as_deref(),
            Some("key-a")
        );
        assert_eq!(
            store
                .control_reads()
                .browser_device_key("cowboy_user", "token", 499)
                .await
                .unwrap()
                .as_deref(),
            Some("key-a")
        );
        assert_eq!(
            store
                .browser_device_key("cowboy_admin", "token", 499)
                .await
                .unwrap(),
            None
        );
        assert!(
            store
                .bind_browser_device("cowboy_user", "token", "key-b", 200, 900)
                .await
                .is_err()
        );
        // The refused binding also takes back its clean-up of expired rows.
        assert_eq!(
            store
                .browser_device_key("cowboy_user", "expired", 149)
                .await
                .unwrap()
                .as_deref(),
            Some("key-old")
        );
        assert_eq!(
            store
                .browser_device_key("cowboy_user", "token", 499)
                .await
                .unwrap()
                .as_deref(),
            Some("key-a")
        );
        assert_eq!(
            store
                .browser_device_key("cowboy_user", "token", 500)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .control_reads()
                .browser_device_key("cowboy_user", "token", 500)
                .await
                .unwrap(),
            None
        );
        store
            .bind_browser_device("cowboy_user", "rotated-token", "key-a", 500, 900)
            .await
            .unwrap();
        assert_eq!(
            store
                .browser_device_key("cowboy_user", "token", 499)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn sqlite_binding_is_immutable_scoped_and_expires() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        binding_contract(&store).await;
    }
}
