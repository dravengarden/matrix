//! The passkeys and their ceremonies, in SQLite.

use crate::store::sqlite::{SqliteStorage, now_ms};
use crate::store::*;

#[derive(sqlx::FromRow)]
struct SqliteUserPasskeyRow {
    id: String,
    user_id: String,
    credential_id: String,
    nickname: String,
    passkey_json: String,
    created_at_ms: i64,
    last_used_at_ms: Option<i64>,
}

impl SqliteUserPasskeyRow {
    fn into_passkey(self) -> crate::passkey::UserPasskey {
        crate::passkey::UserPasskey {
            id: self.id,
            user_id: self.user_id,
            credential_id: self.credential_id,
            nickname: self.nickname,
            passkey_json: self.passkey_json,
            created_at_ms: self.created_at_ms,
            last_used_at_ms: self.last_used_at_ms,
        }
    }
}

#[derive(sqlx::FromRow)]
struct SqlitePasskeyPolicyRow {
    passkey_reauth_enabled: i64,
    passkey_reauth_interval_ms: i64,
    last_step_up_at_ms: Option<i64>,
    passkey_count: i64,
}

impl SqlitePasskeyPolicyRow {
    fn into_policy(self) -> crate::passkey::PasskeyPolicy {
        crate::passkey::PasskeyPolicy {
            enabled: self.passkey_reauth_enabled != 0,
            reauth_after_ms: self.passkey_reauth_interval_ms,
            last_step_up_at_ms: self.last_step_up_at_ms,
            passkey_count: u32::try_from(self.passkey_count.max(0)).unwrap_or(0),
        }
    }
}

impl SqliteStorage {
    pub(in crate::store) async fn list_user_passkeys(
        &self,
        user_id: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        let rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, user_id, credential_id, nickname, passkey_json, created_at_ms, \
             last_used_at_ms FROM user_passkeys WHERE user_id = ?1 ORDER BY created_at_ms",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user passkeys for {user_id}"))?;
        Ok(rows
            .into_iter()
            .map(SqliteUserPasskeyRow::into_passkey)
            .collect())
    }

    pub(in crate::store) async fn insert_user_passkey(
        &self,
        passkey: &crate::passkey::UserPasskey,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO user_passkeys (id, user_id, credential_id, nickname, passkey_json, \
             created_at_ms, last_used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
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
        .context("INSERT SQLite user passkey")?;
        Ok(())
    }

    pub(in crate::store) async fn delete_user_passkey(
        &self,
        user_id: &str,
        passkey_id: &str,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user passkey deletion")?;
        let result = sql::query("DELETE FROM user_passkeys WHERE id = ?1 AND user_id = ?2")
            .bind(passkey_id)
            .bind(user_id)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("DELETE SQLite user passkey {passkey_id}"))?;
        if result.rows_affected() == 1 {
            let remaining = sql::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM user_passkeys WHERE user_id = ?1",
            )
            .bind(user_id)
            .fetch_one(&mut *transaction)
            .await
            .context("COUNT remaining SQLite user passkeys")?;
            if remaining == 0 {
                sql::query(
                    "UPDATE users SET passkey_reauth_enabled = 0, updated_at_ms = ?2 \
                     WHERE id = ?1",
                )
                .bind(user_id)
                .bind(now_ms())
                .execute(&mut *transaction)
                .await
                .context("DISABLE SQLite Passkey refresh after final passkey deletion")?;
            }
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user passkey deletion")?;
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
            "UPDATE user_passkeys SET passkey_json = ?3, last_used_at_ms = ?4 \
             WHERE id = ?1 AND user_id = ?2",
        )
        .bind(passkey_id)
        .bind(user_id)
        .bind(passkey_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite user passkey {passkey_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "passkey not found");
        Ok(())
    }

    pub(in crate::store) async fn user_passkey_policy(
        &self,
        user_id: &str,
    ) -> Result<Option<crate::passkey::PasskeyPolicy>> {
        let row = sql::query_as::<_, SqlitePasskeyPolicyRow>(
            "SELECT passkey_reauth_enabled, \
             passkey_verification_interval_ms AS passkey_reauth_interval_ms, last_step_up_at_ms, \
             (SELECT COUNT(*) FROM user_passkeys WHERE user_id = ?1) AS passkey_count \
             FROM users WHERE id = ?1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite passkey policy {user_id}"))?;
        Ok(row.map(SqlitePasskeyPolicyRow::into_policy))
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
            .context("BEGIN SQLite Passkey refresh update")?;
        let result = sql::query(
            "UPDATE users SET passkey_reauth_enabled = ?2, \
             passkey_verification_interval_ms = ?3, \
             passkey_reauth_interval_ms = CASE \
             WHEN ?3 IN (3600000, 7200000, 10800000, 14400000, 21600000) THEN 14400000 \
             WHEN ?3 = 43200000 THEN 43200000 \
             WHEN ?3 IN (86400000, 172800000) THEN 86400000 \
             ELSE 259200000 END, \
             passkey_refresh_interval_ms = 86400000, \
             updated_at_ms = ?4 WHERE id = ?1 AND (?2 = 0 OR EXISTS ( \
             SELECT 1 FROM user_passkeys WHERE user_id = ?1))",
        )
        .bind(user_id)
        .bind(i64::from(enabled))
        .bind(reauth_after_ms)
        .bind(now_ms())
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("UPDATE SQLite passkey reauth {user_id}"))?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "user not found or no Passkey is registered"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite Passkey refresh update")?;
        Ok(())
    }

    pub(in crate::store) async fn upsert_external_passkey_ceremony(
        &self,
        ceremony: &crate::passkey::ExternalPasskeyCeremonyRecord,
    ) -> Result<()> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite external Passkey ceremony upsert")?;
        sql::query("DELETE FROM external_passkey_ceremonies WHERE expires_at_ms <= ?1")
            .bind(now_ms())
            .execute(&mut *transaction)
            .await
            .context("PURGE SQLite external Passkey ceremonies")?;
        sql::query(
            "INSERT INTO external_passkey_ceremonies \
             (transaction_hash, ceremony_json, expires_at_ms, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (transaction_hash) DO UPDATE SET \
             ceremony_json = excluded.ceremony_json, expires_at_ms = excluded.expires_at_ms",
        )
        .bind(&ceremony.transaction_hash)
        .bind(&ceremony.ceremony_json)
        .bind(ceremony.expires_at_ms)
        .bind(ceremony.created_at_ms)
        .execute(&mut *transaction)
        .await
        .context("UPSERT SQLite external Passkey ceremony")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite external Passkey ceremony upsert")?;
        Ok(())
    }

    pub(in crate::store) async fn external_passkey_ceremony(
        &self,
        transaction_hash: &str,
        now_ms: i64,
    ) -> Result<Option<crate::passkey::ExternalPasskeyCeremonyRecord>> {
        let row = sql::query_as::<_, (String, String, i64, i64)>(
            "SELECT transaction_hash, ceremony_json, expires_at_ms, created_at_ms \
             FROM external_passkey_ceremonies \
             WHERE transaction_hash = ?1 AND expires_at_ms > ?2",
        )
        .bind(transaction_hash)
        .bind(now_ms)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite external Passkey ceremony")?;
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
        sql::query("UPDATE users SET last_step_up_at_ms = ?2 WHERE id = ?1")
            .bind(user_id)
            .bind(now_ms)
            .execute(&self.pool)
            .await
            .with_context(|| format!("TOUCH SQLite last step-up {user_id}"))?;
        Ok(())
    }

    pub(in crate::store) async fn list_admin_passkeys(
        &self,
        account: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        let rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, account AS user_id, credential_id, nickname, passkey_json, created_at_ms, \
             last_used_at_ms FROM admin_passkeys WHERE account = ?1 ORDER BY created_at_ms",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite admin passkeys for {account}"))?;
        Ok(rows
            .into_iter()
            .map(SqliteUserPasskeyRow::into_passkey)
            .collect())
    }

    pub(in crate::store) async fn insert_admin_passkey(
        &self,
        passkey: &crate::passkey::UserPasskey,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO admin_passkeys (id, account, credential_id, nickname, passkey_json, \
             created_at_ms, last_used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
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
        .context("INSERT SQLite admin passkey")?;
        Ok(())
    }

    pub(in crate::store) async fn delete_admin_passkey(
        &self,
        account: &str,
        passkey_id: &str,
    ) -> Result<u64> {
        let result = sql::query("DELETE FROM admin_passkeys WHERE id = ?1 AND account = ?2")
            .bind(passkey_id)
            .bind(account)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE SQLite admin passkey {passkey_id}"))?;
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
            "UPDATE admin_passkeys SET passkey_json = ?3, last_used_at_ms = ?4 \
             WHERE id = ?1 AND account = ?2",
        )
        .bind(passkey_id)
        .bind(account)
        .bind(passkey_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite admin passkey {passkey_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "passkey not found");
        Ok(())
    }

    pub(in crate::store) async fn count_admin_passkeys(&self, account: &str) -> Result<u32> {
        let count: (i64,) = sql::query_as("SELECT COUNT(*) FROM admin_passkeys WHERE account = ?1")
            .bind(account)
            .fetch_one(&self.pool)
            .await
            .with_context(|| format!("COUNT SQLite admin passkeys {account}"))?;
        Ok(u32::try_from(count.0.max(0)).unwrap_or(0))
    }

    pub(in crate::store) async fn clear_user_passkey_reauth(&self, user_id: &str) -> Result<()> {
        sql::query("UPDATE users SET passkey_reauth_enabled = 0, updated_at_ms = ?2 WHERE id = ?1")
            .bind(user_id)
            .bind(now_ms())
            .execute(&self.pool)
            .await
            .context("CLEAR SQLite user Passkey reauth")?;
        Ok(())
    }

    pub(in crate::store) async fn set_user_passkey_reauth_flags(
        &self,
        user_id: &str,
        enabled: bool,
        reauth_after_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE users SET passkey_reauth_enabled = ?2, \
             passkey_verification_interval_ms = ?3, \
             passkey_reauth_interval_ms = CASE \
             WHEN ?3 IN (3600000, 7200000, 10800000, 14400000, 21600000) THEN 14400000 \
             WHEN ?3 = 43200000 THEN 43200000 \
             WHEN ?3 IN (86400000, 172800000) THEN 86400000 \
             ELSE 259200000 END, \
             passkey_refresh_interval_ms = 86400000, \
             updated_at_ms = ?4 WHERE id = ?1",
        )
        .bind(user_id)
        .bind(i64::from(enabled))
        .bind(reauth_after_ms)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite passkey reauth flags {user_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user not found");
        Ok(())
    }

    pub(in crate::store) async fn export_passkey_snapshot(&self) -> Result<PasskeySnapshot> {
        let user_rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, user_id, credential_id, nickname, passkey_json, created_at_ms, \
             last_used_at_ms FROM user_passkeys",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT SQLite user passkeys")?;
        let admin_rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, account AS user_id, credential_id, nickname, passkey_json, \
             created_at_ms, last_used_at_ms FROM admin_passkeys",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT SQLite admin passkeys")?;
        let ceremonies = sql::query_as::<_, (String, String, i64, i64)>(
            "SELECT transaction_hash, ceremony_json, expires_at_ms, created_at_ms \
             FROM external_passkey_ceremonies",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT SQLite external Passkey ceremonies")?;
        Ok(PasskeySnapshot {
            user: user_rows
                .into_iter()
                .map(SqliteUserPasskeyRow::into_passkey)
                .collect(),
            admin: admin_rows
                .into_iter()
                .map(SqliteUserPasskeyRow::into_passkey)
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
