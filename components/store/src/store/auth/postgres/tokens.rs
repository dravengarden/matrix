//! The API tokens, in PostgreSQL.

use crate::store::*;

#[derive(sqlx::FromRow)]
struct ProductApiTokenRow {
    id: String,
    user_id: String,
    name: String,
    token_prefix: String,
    token_hash: String,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
}

impl ProductApiToken {
    fn from_pg(row: ProductApiTokenRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            name: row.name,
            token_prefix: row.token_prefix,
            token_hash: row.token_hash,
            created_at_ms: row.created_at.timestamp_millis(),
            expires_at_ms: row.expires_at.map(|value| value.timestamp_millis()),
            last_used_at_ms: row.last_used_at.map(|value| value.timestamp_millis()),
            revoked_at_ms: row.revoked_at.map(|value| value.timestamp_millis()),
        }
    }
}

impl PostgresStorage {
    pub(in crate::store) async fn revoke_user_api_tokens_for_user(
        &self,
        user_id: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET revoked_at = now() \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("REVOKE user API tokens for {user_id}"))?;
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
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at, event_type, actor_user_id, \
             principal_class, detail) VALUES (to_timestamp($6::double precision / 1000), \
             'automation_credential_issued', $1, 'human', jsonb_build_object( \
             'credential_id', $2, 'name', $3, 'scopes', to_jsonb($4::text[]), \
             'expires_at_ms', $5::bigint))",
        )
        .bind(user_id)
        .bind(credential_id)
        .bind(name)
        .bind(scopes)
        .bind(expires_at_ms)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .context("AUDIT automation credential issuance")?;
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
             created_at, expires_at, last_used_at, revoked_at) VALUES ( \
             $1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000), \
             to_timestamp($8::double precision / 1000), \
             to_timestamp($9::double precision / 1000))",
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
            unique_constraint_error(error, "token hash already exists", "INSERT user API token")
        })?;
        Ok(())
    }

    pub(in crate::store) async fn user_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductApiToken>> {
        let row = sql::query_as::<_, ProductApiTokenRow>(
            "SELECT id, user_id, name, token_prefix, token_hash, created_at, expires_at, \
             last_used_at, revoked_at FROM user_api_tokens WHERE token_hash = $1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT user API token")?;
        Ok(row.map(ProductApiToken::from_pg))
    }

    pub(in crate::store) async fn list_user_api_tokens_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<ProductApiToken>> {
        let rows = sql::query_as::<_, ProductApiTokenRow>(
            "SELECT id, user_id, name, token_prefix, token_hash, created_at, expires_at, \
             last_used_at, revoked_at FROM user_api_tokens \
             WHERE user_id = $1 AND revoked_at IS NULL ORDER BY created_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT user API tokens for {user_id}"))?;
        Ok(rows.into_iter().map(ProductApiToken::from_pg).collect())
    }

    pub(in crate::store) async fn revoke_user_api_token_for_user(
        &self,
        user_id: &str,
        token_id: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET revoked_at = now() \
             WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
        )
        .bind(token_id)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("REVOKE user API token {token_id}"))?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn touch_user_api_token_last_used(
        &self,
        token_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET last_used_at = to_timestamp($2::double precision / 1000) \
             WHERE id = $1 AND revoked_at IS NULL \
             AND (last_used_at IS NULL OR last_used_at <= \
                  to_timestamp(($2::double precision - $3::double precision) / 1000))",
        )
        .bind(token_id)
        .bind(now_ms)
        .bind(crate::product_auth::API_TOKEN_LAST_USED_TOUCH_MS)
        .execute(&self.pool)
        .await
        .with_context(|| format!("TOUCH user API token {token_id}"))?;
        Ok(result.rows_affected())
    }
}
