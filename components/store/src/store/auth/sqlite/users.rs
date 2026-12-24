//! The users, in SQLite.

use crate::store::sqlite::{SqliteStorage, now_ms};
use crate::store::*;

#[derive(sqlx::FromRow)]
struct SqliteProductUserRow {
    id: String,
    username: String,
    password_algo: String,
    password_hash: String,
    created_at_ms: i64,
    updated_at_ms: i64,
    disabled_at_ms: Option<i64>,
}

impl From<SqliteProductUserRow> for ProductUser {
    fn from(row: SqliteProductUserRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            password_algo: row.password_algo,
            password_hash: row.password_hash,
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            disabled_at_ms: row.disabled_at_ms,
        }
    }
}

impl SqliteStorage {
    pub(in crate::store) async fn insert_user(&self, user: &ProductUser) -> Result<()> {
        anyhow::ensure!(
            valid_product_user_id(&user.id),
            "user id must be 32 hex characters"
        );
        let username = normalized_product_username(&user.username)?;
        anyhow::ensure!(
            !user.password_hash.is_empty(),
            "password hash cannot be empty"
        );
        sql::query(
            "INSERT INTO users (id, username, password_algo, password_hash, created_at_ms, \
             updated_at_ms, disabled_at_ms, passkey_reauth_enabled, passkey_reauth_interval_ms, \
             passkey_verification_interval_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?8)",
        )
        .bind(&user.id)
        .bind(&username)
        .bind(&user.password_algo)
        .bind(&user.password_hash)
        .bind(user.created_at_ms)
        .bind(user.updated_at_ms)
        .bind(user.disabled_at_ms)
        .bind(crate::passkey::DEFAULT_PASSKEY_REAUTH_AFTER_MS)
        .execute(&self.pool)
        .await
        .map_err(|error| {
            unique_constraint_error(error, "account already exists", "INSERT SQLite user")
        })?;
        Ok(())
    }

    pub(in crate::store) async fn user_by_id(&self, id: &str) -> Result<Option<ProductUser>> {
        let row = sql::query_as::<_, SqliteProductUserRow>(
            "SELECT id, username, password_algo, password_hash, created_at_ms, updated_at_ms, \
             disabled_at_ms FROM users WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user {id}"))?;
        Ok(row.map(ProductUser::from))
    }

    pub(in crate::store) async fn user_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ProductUser>> {
        let username = normalized_product_username(username)?;
        let row = sql::query_as::<_, SqliteProductUserRow>(
            "SELECT id, username, password_algo, password_hash, created_at_ms, updated_at_ms, \
             disabled_at_ms FROM users WHERE username = ?1",
        )
        .bind(&username)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user by username {username}"))?;
        Ok(row.map(ProductUser::from))
    }

    pub(in crate::store) async fn list_users(&self) -> Result<Vec<ProductUser>> {
        let rows = sql::query_as::<_, SqliteProductUserRow>(
            "SELECT id, username, password_algo, password_hash, created_at_ms, updated_at_ms, \
             disabled_at_ms FROM users ORDER BY username",
        )
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite users")?;
        Ok(rows.into_iter().map(ProductUser::from).collect())
    }

    pub(in crate::store) async fn update_user_password(
        &self,
        id: &str,
        password_algo: &str,
        password_hash: &str,
    ) -> Result<()> {
        anyhow::ensure!(!password_hash.is_empty(), "password hash cannot be empty");
        let changed_at_ms = now_ms();
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite password update")?;
        let result = sql::query(
            "UPDATE users SET password_algo = ?2, password_hash = ?3, updated_at_ms = ?4 \
             WHERE id = ?1",
        )
        .bind(id)
        .bind(password_algo)
        .bind(password_hash)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("UPDATE SQLite user password {id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user {id} not found");
        sql::query("DELETE FROM user_sessions WHERE user_id = ?1")
            .bind(id)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("DELETE SQLite sessions after password update for {id}"))?;
        sql::query(
            "UPDATE user_api_tokens SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(id)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite API tokens after password update for {id}"))?;
        sql::query(
            "UPDATE user_devices SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(id)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite devices after password update for {id}"))?;
        sql::query(
            "UPDATE user_device_refresh_tokens SET revoked_at_ms = ?2 \
             WHERE revoked_at_ms IS NULL AND device_id IN \
             (SELECT id FROM user_devices WHERE user_id = ?1)",
        )
        .bind(id)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite device refresh after password update for {id}"))?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite password update")?;
        Ok(())
    }

    pub(in crate::store) async fn set_user_disabled_at(
        &self,
        id: &str,
        disabled_at_ms: Option<i64>,
    ) -> Result<()> {
        let result =
            sql::query("UPDATE users SET disabled_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1")
                .bind(id)
                .bind(disabled_at_ms)
                .bind(now_ms())
                .execute(&self.pool)
                .await
                .with_context(|| format!("UPDATE SQLite user disabled_at {id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user {id} not found");
        Ok(())
    }

    pub(in crate::store) async fn delete_user(&self, id: &str) -> Result<()> {
        sql::query("DELETE FROM users WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE SQLite user {id}"))?;
        Ok(())
    }
}
