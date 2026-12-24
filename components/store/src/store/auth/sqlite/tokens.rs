//! The API tokens, in SQLite.

use crate::store::sqlite::{SqliteStorage, now_ms};
use crate::store::*;

#[derive(sqlx::FromRow)]
struct SqliteProductApiTokenRow {
    id: String,
    user_id: String,
    name: String,
    token_prefix: String,
    token_hash: String,
    created_at_ms: i64,
    expires_at_ms: Option<i64>,
    last_used_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
}

impl From<SqliteProductApiTokenRow> for ProductApiToken {
    fn from(row: SqliteProductApiTokenRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            name: row.name,
            token_prefix: row.token_prefix,
            token_hash: row.token_hash,
            created_at_ms: row.created_at_ms,
            expires_at_ms: row.expires_at_ms,
            last_used_at_ms: row.last_used_at_ms,
            revoked_at_ms: row.revoked_at_ms,
        }
    }
}

impl SqliteStorage {
    pub(in crate::store) async fn revoke_user_api_tokens_for_user(
        &self,
        user_id: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("REVOKE SQLite user API tokens for {user_id}"))?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn record_automation_credential_issued(
        &self,
        user_id: &str,
        credential_id: &str,
        name: &str,
        scopes: &[String],
        expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<()> {
        anyhow::ensure!(valid_product_user_id(user_id), "invalid product user id");
        anyhow::ensure!(
            valid_product_user_id(credential_id),
            "invalid credential id"
        );
        anyhow::ensure!(
            (1..=64).contains(&name.chars().count()),
            "invalid credential name"
        );
        anyhow::ensure!(expires_at_ms > now_ms, "expired automation credential");
        anyhow::ensure!(
            !scopes.is_empty()
                && scopes.iter().all(|scope| {
                    matches!(scope.as_str(), "api:read" | "sessions:write" | "websocket")
                }),
            "invalid automation credential scopes"
        );
        let detail = serde_json::json!({
            "credential_id": credential_id,
            "name": name,
            "scopes": scopes,
            "expires_at_ms": expires_at_ms,
        })
        .to_string();
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at_ms, event_type, actor_user_id, \
             principal_class, detail_json) VALUES (?1, 'automation_credential_issued', \
             ?2, 'human', ?3)",
        )
        .bind(now_ms)
        .bind(user_id)
        .bind(detail)
        .execute(&self.pool)
        .await
        .context("AUDIT SQLite automation credential issuance")?;
        Ok(())
    }

    pub(in crate::store) async fn insert_user_api_token(
        &self,
        token: &ProductApiToken,
    ) -> Result<()> {
        anyhow::ensure!(
            valid_product_user_id(&token.id),
            "token id must be 32 hex characters"
        );
        anyhow::ensure!(!token.token_hash.is_empty(), "token hash cannot be empty");
        sql::query(
            "INSERT INTO user_api_tokens (id, user_id, name, token_prefix, token_hash, \
             created_at_ms, expires_at_ms, last_used_at_ms, revoked_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(&token.id)
        .bind(&token.user_id)
        .bind(&token.name)
        .bind(&token.token_prefix)
        .bind(&token.token_hash)
        .bind(token.created_at_ms)
        .bind(token.expires_at_ms)
        .bind(token.last_used_at_ms)
        .bind(token.revoked_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| {
            unique_constraint_error(
                error,
                "token hash already exists",
                "INSERT SQLite user API token",
            )
        })?;
        Ok(())
    }

    pub(in crate::store) async fn user_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductApiToken>> {
        let row = sql::query_as::<_, SqliteProductApiTokenRow>(
            "SELECT id, user_id, name, token_prefix, token_hash, created_at_ms, expires_at_ms, \
             last_used_at_ms, revoked_at_ms FROM user_api_tokens WHERE token_hash = ?1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite user API token")?;
        Ok(row.map(ProductApiToken::from))
    }

    pub(in crate::store) async fn list_user_api_tokens_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<ProductApiToken>> {
        let rows = sql::query_as::<_, SqliteProductApiTokenRow>(
            "SELECT id, user_id, name, token_prefix, token_hash, created_at_ms, expires_at_ms, \
             last_used_at_ms, revoked_at_ms FROM user_api_tokens \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL ORDER BY created_at_ms DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user API tokens for {user_id}"))?;
        Ok(rows.into_iter().map(ProductApiToken::from).collect())
    }

    pub(in crate::store) async fn revoke_user_api_token_for_user(
        &self,
        user_id: &str,
        token_id: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET revoked_at_ms = ?3 \
             WHERE id = ?1 AND user_id = ?2 AND revoked_at_ms IS NULL",
        )
        .bind(token_id)
        .bind(user_id)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("REVOKE SQLite user API token {token_id}"))?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn touch_user_api_token_last_used(
        &self,
        token_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET last_used_at_ms = ?2 \
             WHERE id = ?1 AND revoked_at_ms IS NULL \
             AND (last_used_at_ms IS NULL OR last_used_at_ms <= ?2 - ?3)",
        )
        .bind(token_id)
        .bind(now_ms)
        .bind(crate::product_auth::API_TOKEN_LAST_USED_TOUCH_MS)
        .execute(&self.pool)
        .await
        .with_context(|| format!("TOUCH SQLite user API token {token_id}"))?;
        Ok(result.rows_affected())
    }
}
