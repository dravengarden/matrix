//! The devices and their refresh tokens, in PostgreSQL.

use crate::store::*;

#[derive(sqlx::FromRow)]
struct ProductDeviceRow {
    id: String,
    user_id: String,
    name: String,
    public_key: String,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
}

impl ProductDevice {
    fn from_pg(row: ProductDeviceRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            name: row.name,
            public_key: row.public_key,
            created_at_ms: row.created_at.timestamp_millis(),
            last_used_at_ms: row.last_used_at.map(|value| value.timestamp_millis()),
            revoked_at_ms: row.revoked_at.map(|value| value.timestamp_millis()),
        }
    }
}

#[derive(sqlx::FromRow)]
struct ProductDeviceRefreshTokenRow {
    token_hash: String,
    device_id: String,
    family_id: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
}

impl ProductDeviceRefreshToken {
    fn from_pg(row: ProductDeviceRefreshTokenRow) -> Self {
        Self {
            token_hash: row.token_hash,
            device_id: row.device_id,
            family_id: row.family_id,
            created_at_ms: row.created_at.timestamp_millis(),
            expires_at_ms: row.expires_at.timestamp_millis(),
            used_at_ms: row.used_at.map(|value| value.timestamp_millis()),
            revoked_at_ms: row.revoked_at.map(|value| value.timestamp_millis()),
        }
    }
}

async fn insert_pg_device_refresh(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    refresh: &ProductDeviceRefreshToken,
) -> Result<()> {
    sql::query(
        "INSERT INTO user_device_refresh_tokens (token_hash, device_id, family_id, created_at, \
         expires_at, used_at, revoked_at) VALUES ($1, $2, $3, \
         to_timestamp($4::double precision / 1000), \
         to_timestamp($5::double precision / 1000), \
         to_timestamp($6::double precision / 1000), \
         to_timestamp($7::double precision / 1000))",
    )
    .bind(&refresh.token_hash)
    .bind(&refresh.device_id)
    .bind(&refresh.family_id)
    .bind(refresh.created_at_ms)
    .bind(refresh.expires_at_ms)
    .bind(refresh.used_at_ms)
    .bind(refresh.revoked_at_ms)
    .execute(&mut **transaction)
    .await
    .context("INSERT user device refresh token")?;
    Ok(())
}

impl PostgresStorage {
    pub(in crate::store) async fn insert_user_device(
        &self,
        device: &ProductDevice,
        refresh: &ProductDeviceRefreshToken,
    ) -> Result<()> {
        validate_user_device(device, refresh)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user device insert")?;
        sql::query(
            "INSERT INTO user_devices (id, user_id, name, public_key, created_at, \
             last_used_at, revoked_at) VALUES ($1, $2, $3, $4, \
             to_timestamp($5::double precision / 1000), \
             to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000))",
        )
        .bind(&device.id)
        .bind(&device.user_id)
        .bind(&device.name)
        .bind(&device.public_key)
        .bind(device.created_at_ms)
        .bind(device.last_used_at_ms)
        .bind(device.revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT user device")?;
        insert_pg_device_refresh(&mut transaction, refresh).await?;
        sql::commit(transaction)
            .await
            .context("COMMIT user device insert")?;
        Ok(())
    }

    pub(in crate::store) async fn admit_user_device(
        &self,
        device: &ProductDevice,
        refresh: &ProductDeviceRefreshToken,
        limit: u32,
        enforce: bool,
    ) -> Result<ProductDeviceAdmission> {
        validate_user_device(device, refresh)?;
        anyhow::ensure!(limit > 0, "authorized client limit must be positive");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user device admission")?;
        let locked =
            sql::query_scalar::<_, String>("SELECT id FROM users WHERE id = $1 FOR UPDATE")
                .bind(&device.user_id)
                .fetch_optional(&mut *transaction)
                .await
                .context("LOCK user for device admission")?;
        anyhow::ensure!(locked.is_some(), "user is unavailable");
        let active = sql::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_devices WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(&device.user_id)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active user devices")?;
        let limit_i64 = i64::from(limit);
        if enforce && active >= limit_i64 {
            sql::commit(transaction)
                .await
                .context("COMMIT full device admission")?;
            return Ok(ProductDeviceAdmission::CapacityFull {
                active_clients: u32::try_from(active).unwrap_or(u32::MAX),
                limit,
            });
        }
        sql::query(
            "INSERT INTO user_devices (id, user_id, name, public_key, created_at, \
             last_used_at, revoked_at) VALUES ($1, $2, $3, $4, \
             to_timestamp($5::double precision / 1000), \
             to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000))",
        )
        .bind(&device.id)
        .bind(&device.user_id)
        .bind(&device.name)
        .bind(&device.public_key)
        .bind(device.created_at_ms)
        .bind(device.last_used_at_ms)
        .bind(device.revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT admitted user device")?;
        insert_pg_device_refresh(&mut transaction, refresh).await?;
        sql::commit(transaction)
            .await
            .context("COMMIT user device admission")?;
        Ok(ProductDeviceAdmission::Admitted {
            active_clients: u32::try_from(active.saturating_add(1)).unwrap_or(u32::MAX),
            limit,
            observed_overflow: active >= limit_i64,
        })
    }

    pub(in crate::store) async fn list_user_devices_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<ProductDevice>> {
        let rows = sql::query_as::<_, ProductDeviceRow>(
            "SELECT id, user_id, name, public_key, created_at, last_used_at, revoked_at \
             FROM user_devices WHERE user_id = $1 AND revoked_at IS NULL \
             ORDER BY created_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT user devices for {user_id}"))?;
        Ok(rows.into_iter().map(ProductDevice::from_pg).collect())
    }

    pub(in crate::store) async fn user_device_refresh_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(ProductDevice, ProductDeviceRefreshToken)>> {
        let refresh = sql::query_as::<_, ProductDeviceRefreshTokenRow>(
            "SELECT token_hash, device_id, family_id, created_at, expires_at, used_at, revoked_at \
             FROM user_device_refresh_tokens WHERE token_hash = $1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT user device refresh token")?;
        let Some(refresh) = refresh else {
            return Ok(None);
        };
        let device = sql::query_as::<_, ProductDeviceRow>(
            "SELECT id, user_id, name, public_key, created_at, last_used_at, revoked_at \
             FROM user_devices WHERE id = $1",
        )
        .bind(&refresh.device_id)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT user device for refresh token")?;
        Ok(device.map(|device| {
            (
                ProductDevice::from_pg(device),
                ProductDeviceRefreshToken::from_pg(refresh),
            )
        }))
    }

    pub(in crate::store) async fn rotate_user_device_refresh(
        &self,
        previous_token_hash: &str,
        refresh: &ProductDeviceRefreshToken,
        now_ms: i64,
    ) -> Result<bool> {
        validate_device_refresh(refresh)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN device refresh rotation")?;
        let consumed = sql::query(
            "UPDATE user_device_refresh_tokens SET used_at = \
             to_timestamp($4::double precision / 1000) \
             WHERE token_hash = $1 AND device_id = $2 AND family_id = $3 \
             AND used_at IS NULL AND revoked_at IS NULL \
             AND expires_at > to_timestamp($4::double precision / 1000)",
        )
        .bind(previous_token_hash)
        .bind(&refresh.device_id)
        .bind(&refresh.family_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("CONSUME user device refresh token")?;
        if consumed.rows_affected() != 1 {
            sql::rollback(transaction)
                .await
                .context("ROLLBACK unavailable device refresh")?;
            return Ok(false);
        }
        insert_pg_device_refresh(&mut transaction, refresh).await?;
        sql::query("UPDATE user_devices SET last_used_at = to_timestamp($2::double precision / 1000) WHERE id = $1 AND revoked_at IS NULL")
            .bind(&refresh.device_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("TOUCH refreshed user device")?;
        sql::commit(transaction)
            .await
            .context("COMMIT device refresh rotation")?;
        Ok(true)
    }

    pub(in crate::store) async fn revoke_user_device_scoped(
        &self,
        user_id: Option<&str>,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user device revoke")?;
        let result = match user_id {
            Some(user_id) => sql::query(
                "UPDATE user_devices SET revoked_at = to_timestamp($3::double precision / 1000) \
                 WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
            )
            .bind(device_id)
            .bind(user_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await,
            None => sql::query(
                "UPDATE user_devices SET revoked_at = to_timestamp($2::double precision / 1000) \
                 WHERE id = $1 AND revoked_at IS NULL",
            )
            .bind(device_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await,
        }
        .context("REVOKE user device")?;
        if result.rows_affected() == 1 {
            sql::query(
                "UPDATE user_device_refresh_tokens SET revoked_at = \
                 to_timestamp($2::double precision / 1000) \
                 WHERE device_id = $1 AND revoked_at IS NULL",
            )
            .bind(device_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("REVOKE user device refresh tokens")?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT user device revoke")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn revoke_user_device_for_user(
        &self,
        user_id: &str,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        self.revoke_user_device_scoped(Some(user_id), device_id, now_ms)
            .await
    }

    pub(in crate::store) async fn revoke_user_device(
        &self,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        self.revoke_user_device_scoped(None, device_id, now_ms)
            .await
    }

    pub(in crate::store) async fn revoke_user_devices_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user devices revoke")?;
        let result = sql::query(
            "UPDATE user_devices SET revoked_at = to_timestamp($2::double precision / 1000) \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all user devices")?;
        sql::query(
            "UPDATE user_device_refresh_tokens SET revoked_at = \
             to_timestamp($2::double precision / 1000) WHERE revoked_at IS NULL \
             AND device_id IN (SELECT id FROM user_devices WHERE user_id = $1)",
        )
        .bind(user_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all user device refresh tokens")?;
        sql::commit(transaction)
            .await
            .context("COMMIT user devices revoke")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn touch_user_device_last_used(
        &self,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_devices SET last_used_at = to_timestamp($2::double precision / 1000) \
             WHERE id = $1 AND revoked_at IS NULL AND (last_used_at IS NULL OR last_used_at <= \
             to_timestamp(($2::double precision - $3::double precision) / 1000))",
        )
        .bind(device_id)
        .bind(now_ms)
        .bind(crate::client_auth::DEVICE_LAST_USED_TOUCH_MS)
        .execute(&self.pool)
        .await
        .with_context(|| format!("TOUCH user device {device_id}"))?;
        Ok(result.rows_affected())
    }
}
