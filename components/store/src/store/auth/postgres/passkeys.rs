//! The passkeys and their ceremonies, in PostgreSQL.

use crate::store::*;

#[derive(sqlx::FromRow)]
struct ProductPasskeyRow {
    id: String,
    user_id: String,
    credential_id: String,
    nickname: String,
    passkey_json: String,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
}

impl ProductPasskeyRow {
    fn into_passkey(self) -> crate::passkey::UserPasskey {
        crate::passkey::UserPasskey {
            id: self.id,
            user_id: self.user_id,
            credential_id: self.credential_id,
            nickname: self.nickname,
            passkey_json: self.passkey_json,
            created_at_ms: self.created_at.timestamp_millis(),
            last_used_at_ms: self.last_used_at.map(|value| value.timestamp_millis()),
        }
    }
}

#[derive(sqlx::FromRow)]
struct ProductPasskeyPolicyRow {
    passkey_reauth_enabled: bool,
    passkey_reauth_interval_ms: i64,
    last_step_up_at: Option<DateTime<Utc>>,
    passkey_count: i64,
}

impl ProductPasskeyPolicyRow {
    fn into_policy(self) -> crate::passkey::PasskeyPolicy {
        crate::passkey::PasskeyPolicy {
            enabled: self.passkey_reauth_enabled,
            reauth_after_ms: self.passkey_reauth_interval_ms,
            last_step_up_at_ms: self.last_step_up_at.map(|value| value.timestamp_millis()),
            passkey_count: u32::try_from(self.passkey_count.max(0)).unwrap_or(0),
        }
    }
}

impl PostgresStorage {
    pub(in crate::store) async fn list_user_passkeys(
        &self,
        user_id: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        let rows = sql::query_as::<_, ProductPasskeyRow>(
            "SELECT id, user_id, credential_id, nickname, passkey_json, created_at, last_used_at \
             FROM user_passkeys WHERE user_id = $1 ORDER BY created_at",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT user passkeys for {user_id}"))?;
        Ok(rows
            .into_iter()
            .map(ProductPasskeyRow::into_passkey)
            .collect())
    }

    pub(in crate::store) async fn insert_user_passkey(
        &self,
        passkey: &crate::passkey::UserPasskey,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO user_passkeys (id, user_id, credential_id, nickname, passkey_json, \
             created_at, last_used_at) VALUES ( \
             $1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000))",
        )
        .bind(&passkey.id)
        .bind(&passkey.user_id)
        .bind(&passkey.credential_id)
        .bind(&passkey.nickname)
        .bind(&passkey.passkey_json)
        .bind(passkey.created_at_ms)
        .bind(passkey.last_used_at_ms)
        .execute(&self.pool)
        .await
        .context("INSERT user passkey")?;
        Ok(())
    }

    pub(in crate::store) async fn delete_user_passkey(
        &self,
        user_id: &str,
        passkey_id: &str,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user passkey deletion")?;
        let result = sql::query("DELETE FROM user_passkeys WHERE id = $1 AND user_id = $2")
            .bind(passkey_id)
            .bind(user_id)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("DELETE user passkey {passkey_id}"))?;
        if result.rows_affected() == 1 {
            let remaining = sql::query_scalar::<_, i64>(
                "SELECT COUNT(*)::bigint FROM user_passkeys WHERE user_id = $1",
            )
            .bind(user_id)
            .fetch_one(&mut *transaction)
            .await
            .context("COUNT remaining user passkeys")?;
            if remaining == 0 {
                sql::query(
                    "UPDATE users SET passkey_reauth_enabled = false, updated_at = now() \
                     WHERE id = $1",
                )
                .bind(user_id)
                .execute(&mut *transaction)
                .await
                .context("DISABLE Passkey refresh after final passkey deletion")?;
            }
        }
        sql::commit(transaction)
            .await
            .context("COMMIT user passkey deletion")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn update_user_passkey(
        &self,
        user_id: &str,
        passkey_id: &str,
        passkey_json: &str,
        now_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE user_passkeys SET passkey_json = $3, \
             last_used_at = to_timestamp($4::double precision / 1000) \
             WHERE id = $1 AND user_id = $2",
        )
        .bind(passkey_id)
        .bind(user_id)
        .bind(passkey_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE user passkey {passkey_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "passkey not found");
        Ok(())
    }

    pub(in crate::store) async fn user_passkey_policy(
        &self,
        user_id: &str,
    ) -> Result<Option<crate::passkey::PasskeyPolicy>> {
        let row = sql::query_as::<_, ProductPasskeyPolicyRow>(
            "SELECT passkey_reauth_enabled, \
             passkey_verification_interval_ms AS passkey_reauth_interval_ms, last_step_up_at, \
             (SELECT COUNT(*) FROM user_passkeys WHERE user_id = $1)::bigint AS passkey_count \
             FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT passkey policy {user_id}"))?;
        Ok(row.map(ProductPasskeyPolicyRow::into_policy))
    }

    pub(in crate::store) async fn set_user_passkey_reauth(
        &self,
        user_id: &str,
        enabled: bool,
        reauth_after_ms: i64,
    ) -> Result<()> {
        anyhow::ensure!(
            crate::passkey::valid_reauth_interval(reauth_after_ms),
            "Passkey refresh interval is unsupported"
        );
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN Passkey refresh update")?;
        let result = sql::query(
            "UPDATE users SET passkey_reauth_enabled = $2, \
             passkey_verification_interval_ms = $3, \
             passkey_reauth_interval_ms = CASE \
             WHEN $3 IN (3600000, 7200000, 10800000, 14400000, 21600000) THEN 14400000 \
             WHEN $3 = 43200000 THEN 43200000 \
             WHEN $3 IN (86400000, 172800000) THEN 86400000 \
             ELSE 259200000 END, \
             passkey_refresh_interval_ms = 86400000, \
             updated_at = now() WHERE id = $1 AND (NOT $2 OR EXISTS ( \
             SELECT 1 FROM user_passkeys WHERE user_id = $1))",
        )
        .bind(user_id)
        .bind(enabled)
        .bind(reauth_after_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("UPDATE passkey reauth {user_id}"))?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "user not found or no Passkey is registered"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT Passkey refresh update")?;
        Ok(())
    }

    pub(in crate::store) async fn upsert_external_passkey_ceremony(
        &self,
        ceremony: &crate::passkey::ExternalPasskeyCeremonyRecord,
    ) -> Result<()> {
        sql::query(
            "WITH purged AS (DELETE FROM external_passkey_ceremonies WHERE expires_at <= now()) \
             INSERT INTO external_passkey_ceremonies \
             (transaction_hash, ceremony_json, expires_at, created_at) \
             VALUES ($1, $2::jsonb, to_timestamp($3::double precision / 1000), \
             to_timestamp($4::double precision / 1000)) \
             ON CONFLICT (transaction_hash) DO UPDATE SET \
             ceremony_json = EXCLUDED.ceremony_json, expires_at = EXCLUDED.expires_at",
        )
        .bind(&ceremony.transaction_hash)
        .bind(&ceremony.ceremony_json)
        .bind(ceremony.expires_at_ms)
        .bind(ceremony.created_at_ms)
        .execute(&self.pool)
        .await
        .context("UPSERT external Passkey ceremony")?;
        Ok(())
    }

    pub(in crate::store) async fn external_passkey_ceremony(
        &self,
        transaction_hash: &str,
        now_ms: i64,
    ) -> Result<Option<crate::passkey::ExternalPasskeyCeremonyRecord>> {
        let row = sql::query_as::<_, (String, String, i64, i64)>(
            "SELECT transaction_hash, ceremony_json::text, \
             (extract(epoch FROM expires_at) * 1000)::bigint, \
             (extract(epoch FROM created_at) * 1000)::bigint \
             FROM external_passkey_ceremonies \
             WHERE transaction_hash = $1 AND expires_at > to_timestamp($2::double precision / 1000)",
        )
        .bind(transaction_hash)
        .bind(now_ms)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT external Passkey ceremony")?;
        Ok(row.map(
            |(transaction_hash, ceremony_json, expires_at_ms, created_at_ms)| {
                crate::passkey::ExternalPasskeyCeremonyRecord {
                    transaction_hash,
                    ceremony_json,
                    expires_at_ms,
                    created_at_ms,
                }
            },
        ))
    }

    pub(in crate::store) async fn touch_user_last_step_up(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<()> {
        sql::query(
            "UPDATE users SET last_step_up_at = to_timestamp($2::double precision / 1000) \
             WHERE id = $1",
        )
        .bind(user_id)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("TOUCH last step-up {user_id}"))?;
        Ok(())
    }

    pub(in crate::store) async fn list_admin_passkeys(
        &self,
        account: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        let rows = sql::query_as::<_, ProductPasskeyRow>(
            "SELECT id, account AS user_id, credential_id, nickname, passkey_json, created_at, \
             last_used_at FROM admin_passkeys WHERE account = $1 ORDER BY created_at",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT admin passkeys for {account}"))?;
        Ok(rows
            .into_iter()
            .map(ProductPasskeyRow::into_passkey)
            .collect())
    }

    pub(in crate::store) async fn insert_admin_passkey(
        &self,
        passkey: &crate::passkey::UserPasskey,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO admin_passkeys (id, account, credential_id, nickname, passkey_json, \
             created_at, last_used_at) VALUES ( \
             $1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000))",
        )
        .bind(&passkey.id)
        .bind(&passkey.user_id)
        .bind(&passkey.credential_id)
        .bind(&passkey.nickname)
        .bind(&passkey.passkey_json)
        .bind(passkey.created_at_ms)
        .bind(passkey.last_used_at_ms)
        .execute(&self.pool)
        .await
        .context("INSERT admin passkey")?;
        Ok(())
    }

    pub(in crate::store) async fn delete_admin_passkey(
        &self,
        account: &str,
        passkey_id: &str,
    ) -> Result<u64> {
        let result = sql::query("DELETE FROM admin_passkeys WHERE id = $1 AND account = $2")
            .bind(passkey_id)
            .bind(account)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE admin passkey {passkey_id}"))?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn update_admin_passkey(
        &self,
        account: &str,
        passkey_id: &str,
        passkey_json: &str,
        now_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE admin_passkeys SET passkey_json = $3, \
             last_used_at = to_timestamp($4::double precision / 1000) \
             WHERE id = $1 AND account = $2",
        )
        .bind(passkey_id)
        .bind(account)
        .bind(passkey_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE admin passkey {passkey_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "passkey not found");
        Ok(())
    }

    pub(in crate::store) async fn count_admin_passkeys(&self, account: &str) -> Result<u32> {
        let count: (i64,) = sql::query_as("SELECT COUNT(*) FROM admin_passkeys WHERE account = $1")
            .bind(account)
            .fetch_one(&self.pool)
            .await
            .with_context(|| format!("COUNT admin passkeys {account}"))?;
        Ok(u32::try_from(count.0.max(0)).unwrap_or(0))
    }

    pub(in crate::store) async fn clear_user_passkey_reauth(&self, user_id: &str) -> Result<()> {
        sql::query(
            "UPDATE users SET passkey_reauth_enabled = false, updated_at = now() WHERE id = $1",
        )
        .bind(user_id)
        .execute(&self.pool)
        .await
        .context("CLEAR user Passkey reauth")?;
        Ok(())
    }

    pub(in crate::store) async fn set_user_passkey_reauth_flags(
        &self,
        user_id: &str,
        enabled: bool,
        reauth_after_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE users SET passkey_reauth_enabled = $2, \
             passkey_verification_interval_ms = $3, \
             passkey_reauth_interval_ms = CASE \
             WHEN $3 IN (3600000, 7200000, 10800000, 14400000, 21600000) THEN 14400000 \
             WHEN $3 = 43200000 THEN 43200000 \
             WHEN $3 IN (86400000, 172800000) THEN 86400000 \
             ELSE 259200000 END, \
             passkey_refresh_interval_ms = 86400000, \
             updated_at = now() WHERE id = $1",
        )
        .bind(user_id)
        .bind(enabled)
        .bind(reauth_after_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE passkey reauth flags {user_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user not found");
        Ok(())
    }

    pub(in crate::store) async fn export_passkey_snapshot(&self) -> Result<PasskeySnapshot> {
        let user_rows = sql::query_as::<_, ProductPasskeyRow>(
            "SELECT id, user_id, credential_id, nickname, passkey_json, created_at, last_used_at \
             FROM user_passkeys",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT user passkeys")?;
        let admin_rows = sql::query_as::<_, ProductPasskeyRow>(
            "SELECT id, account AS user_id, credential_id, nickname, passkey_json, created_at, \
             last_used_at FROM admin_passkeys",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT admin passkeys")?;
        let ceremonies = sql::query_as::<_, (String, String, i64, i64)>(
            "SELECT transaction_hash, ceremony_json::text, \
             (extract(epoch FROM expires_at) * 1000)::bigint, \
             (extract(epoch FROM created_at) * 1000)::bigint \
             FROM external_passkey_ceremonies",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT external Passkey ceremonies")?;
        Ok(PasskeySnapshot {
            user: user_rows
                .into_iter()
                .map(ProductPasskeyRow::into_passkey)
                .collect(),
            admin: admin_rows
                .into_iter()
                .map(ProductPasskeyRow::into_passkey)
                .collect(),
            ceremonies: ceremonies
                .into_iter()
                .map(
                    |(transaction_hash, ceremony_json, expires_at_ms, created_at_ms)| {
                        crate::passkey::ExternalPasskeyCeremonyRecord {
                            transaction_hash,
                            ceremony_json,
                            expires_at_ms,
                            created_at_ms,
                        }
                    },
                )
                .collect(),
        })
    }
}
