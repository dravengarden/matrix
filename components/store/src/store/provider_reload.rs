//! Provider release pin reload and target-checked rollback persistence.

mod binding;

use crate::store::observed_sql as sql;
use anyhow::Context as _;

use super::{
    PostgresStorage, Result, SessionMeta, StorageBackend, Store, UnsupportedSettingKeyError, Utc,
    sqlite::SqliteStorage, status_to_str, strip_nul,
};

impl Store {
    pub async fn reload_provider(&self, meta: &SessionMeta) -> Result<()> {
        let applied = self.reload_provider_with_rollback(meta, None).await?;
        anyhow::ensure!(
            applied,
            "session {} login changed; Provider release not persisted",
            meta.id
        );
        Ok(())
    }

    /// Atomically persist `meta`'s target Provider release pin together with an
    /// optional durable pre-reload rollback setting in a single database
    /// transaction so the target release can never commit without its recovery
    /// intent (R2-H7). Returns `Ok(true)` when committed, `Ok(false)` when
    /// definitively refused by a login-generation CAS mismatch (nothing
    /// written), and `Err(_)` on an ambiguous/transport database error (R3-H8).
    pub async fn reload_provider_with_rollback(
        &self,
        meta: &SessionMeta,
        rollback_setting: Option<(&str, &serde_json::Value)>,
    ) -> Result<bool> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.reload_provider_with_rollback(meta, rollback_setting)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.reload_provider_with_rollback(meta, rollback_setting)
                    .await
            }
        }
    }

    /// Compare-and-set the durable reload rollback setting to `StopAttempted`
    /// inside one database transaction, verifying both the live `sessions` row
    /// release pin and the durable setting's `operation_id` / phase before
    /// updating (R3-H10).
    pub async fn mark_reload_stop_attempted(
        &self,
        session_id: &str,
        rollback_key: &str,
        expected_operation_id: &str,
        expected_target_version: &str,
        expected_target_digest: &str,
        rollback_value: &serde_json::Value,
    ) -> Result<bool> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.mark_reload_stop_attempted(
                    session_id,
                    rollback_key,
                    expected_operation_id,
                    expected_target_version,
                    expected_target_digest,
                    rollback_value,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.mark_reload_stop_attempted(
                    session_id,
                    rollback_key,
                    expected_operation_id,
                    expected_target_version,
                    expected_target_digest,
                    rollback_value,
                )
                .await
            }
        }
    }

    pub async fn rollback_provider_reload(
        &self,
        meta: &SessionMeta,
        expected_target_version: &str,
        expected_target_digest: &str,
    ) -> Result<bool> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.rollback_provider_reload(meta, expected_target_version, expected_target_digest)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.rollback_provider_reload(meta, expected_target_version, expected_target_digest)
                    .await
            }
        }
    }

    /// Read the authoritative durable `(provider_version,
    /// provider_generation_digest, provider_auth_generation)` tuple for a
    /// session, used to settle uncertain timed-out rollback writes without
    /// diverging Hub from SQL (R2-H2).
    pub async fn session_provider_release(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, String, Option<u64>)>> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.session_provider_release(session_id).await,
            StorageBackend::Sqlite(db) => db.session_provider_release(session_id).await,
        }
    }

    /// Read the session's durable release pin together with its rollback
    /// setting value in one database transaction so ambiguous commit or
    /// rollback errors can be reconciled by durable `operation_id` (R3-H8).
    pub async fn session_provider_reload_state(
        &self,
        session_id: &str,
        rollback_key: &str,
    ) -> Result<Option<(String, String, Option<u64>, Option<serde_json::Value>)>> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.session_provider_reload_state(session_id, rollback_key)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.session_provider_reload_state(session_id, rollback_key)
                    .await
            }
        }
    }
}

fn rollback_setting_key_for_session(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        crate::model::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX
    )
}

fn can_advance_stop_attempted_setting(
    existing: &serde_json::Value,
    expected_operation_id: &str,
    expected_target_version: &str,
    expected_target_digest: &str,
    next_value: &serde_json::Value,
) -> bool {
    let Some(obj) = existing.as_object() else {
        return false;
    };
    if obj
        .get("target_version")
        .and_then(serde_json::Value::as_str)
        != Some(expected_target_version)
        || obj.get("target_digest").and_then(serde_json::Value::as_str)
            != Some(expected_target_digest)
    {
        return false;
    }
    let existing_op = obj
        .get("operation_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !expected_operation_id.is_empty()
        && !existing_op.is_empty()
        && existing_op != expected_operation_id
    {
        return false;
    }
    let next_stop = next_value
        .get("stop_command_id")
        .and_then(serde_json::Value::as_str);
    match obj.get("phase").and_then(serde_json::Value::as_str) {
        None | Some("before_stop_attempt") => true,
        Some("stop_attempted") => {
            next_stop.is_some()
                && obj
                    .get("stop_command_id")
                    .and_then(serde_json::Value::as_str)
                    == next_stop
        }
        Some(_) => false,
    }
}

impl PostgresStorage {
    pub(super) async fn reload_provider_with_rollback(
        &self,
        meta: &SessionMeta,
        rollback_setting: Option<(&str, &serde_json::Value)>,
    ) -> Result<bool> {
        let prepared_setting = if let Some((key, value)) = rollback_setting {
            if !crate::model::settings_keys::is_persisted_setting_key(key) {
                return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                    key.to_owned(),
                )));
            }
            let mut value = value.clone();
            strip_nul(&mut value);
            Some((key, value))
        } else {
            None
        };
        let mut tx = sql::begin(&self.pool).await?;
        // A named session's write applies only while the row keeps the login
        // generation the Hub admitted it with, so a committed transition is
        // never overwritten. Other fields of the input are never persisted.
        let result = sql::query(
            "UPDATE sessions SET provider_version = $1, provider_generation_digest = $2, provider_behavior = $3, status = $5, updated_at = now() WHERE id = $4 \
             AND ($7 OR provider_auth_generation IS NOT DISTINCT FROM $6)",
        )
        .bind(&meta.provider_version)
        .bind(&meta.provider_generation_digest)
        .bind(meta.provider_behavior.as_ref().map(serde_json::to_value).transpose()?)
        .bind(&meta.id)
        .bind(status_to_str(meta.status))
        .bind(meta.provider_auth_generation.map(i64::try_from).transpose()?)
        .bind(meta.provider_account_id.is_default())
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 && !meta.provider_account_id.is_default() {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        if result.rows_affected() == 1 {
            super::session_agents::mirror_pg(&mut tx, &meta.id).await?;
        }
        if let Some((key, value)) = prepared_setting {
            sql::query(
                "INSERT INTO settings(key, value, updated_at) VALUES ($1, $2, now()) \
                 ON CONFLICT (key) DO UPDATE SET value = $2, updated_at = now()",
            )
            .bind(key)
            .bind(&value)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPSERT Hub setting {key}"))?;
        }
        sql::commit(tx).await?;
        Ok(true)
    }

    pub(super) async fn mark_reload_stop_attempted(
        &self,
        session_id: &str,
        rollback_key: &str,
        expected_operation_id: &str,
        expected_target_version: &str,
        expected_target_digest: &str,
        rollback_value: &serde_json::Value,
    ) -> Result<bool> {
        if !crate::model::settings_keys::is_persisted_setting_key(rollback_key) {
            return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                rollback_key.to_owned(),
            )));
        }
        let mut next_value = rollback_value.clone();
        strip_nul(&mut next_value);
        let mut tx = sql::begin(&self.pool).await?;
        let session_row: Option<(String, String)> = sql::query_as(
            "SELECT COALESCE(provider_version, ''), COALESCE(provider_generation_digest, '') \
             FROM sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?;
        if session_row.as_ref().is_none_or(|(ver, dig)| {
            ver != expected_target_version || dig != expected_target_digest
        }) {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        let existing: Option<serde_json::Value> =
            sql::query_scalar("SELECT value FROM settings WHERE key = $1 FOR UPDATE")
                .bind(rollback_key)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(existing) = existing else {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        };
        if !can_advance_stop_attempted_setting(
            &existing,
            expected_operation_id,
            expected_target_version,
            expected_target_digest,
            &next_value,
        ) {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        let updated =
            sql::query("UPDATE settings SET value = $2, updated_at = now() WHERE key = $1")
                .bind(rollback_key)
                .bind(&next_value)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("CAS UPDATE Hub setting {rollback_key}"))?;
        if updated.rows_affected() != 1 {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        sql::commit(tx).await?;
        Ok(true)
    }

    pub(super) async fn session_provider_release(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, String, Option<u64>)>> {
        let row: Option<(String, String, Option<i64>)> = sql::query_as(
            "SELECT COALESCE(provider_version, ''), COALESCE(provider_generation_digest, ''), \
             provider_auth_generation FROM sessions WHERE id = $1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(version, digest, auth_gen)| {
            (
                version,
                digest,
                auth_gen.and_then(|g| u64::try_from(g).ok()),
            )
        }))
    }

    pub(super) async fn session_provider_reload_state(
        &self,
        session_id: &str,
        rollback_key: &str,
    ) -> Result<Option<(String, String, Option<u64>, Option<serde_json::Value>)>> {
        let mut tx = sql::begin(&self.pool).await?;
        let row: Option<(String, String, Option<i64>)> = sql::query_as(
            "SELECT COALESCE(provider_version, ''), COALESCE(provider_generation_digest, ''), \
             provider_auth_generation FROM sessions WHERE id = $1",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((version, digest, auth_gen)) = row else {
            sql::commit(tx).await?;
            return Ok(None);
        };
        let setting: Option<serde_json::Value> =
            sql::query_scalar("SELECT value FROM settings WHERE key = $1")
                .bind(rollback_key)
                .fetch_optional(&mut *tx)
                .await?;
        sql::commit(tx).await?;
        Ok(Some((
            version,
            digest,
            auth_gen.and_then(|g| u64::try_from(g).ok()),
            setting,
        )))
    }

    pub(super) async fn rollback_provider_reload(
        &self,
        meta: &SessionMeta,
        expected_target_version: &str,
        expected_target_digest: &str,
    ) -> Result<bool> {
        // Restore the pre-reload release pin and clear the durable rollback
        // setting atomically in one transaction only when the row still belongs
        // to the same Provider/account/login generation AND still holds either
        // the attempted target release or (idempotently) the pre-reload release.
        let mut tx = sql::begin(&self.pool).await?;
        let result = sql::query(
            "UPDATE sessions SET provider_version = $1, provider_generation_digest = $2, provider_behavior = $3, updated_at = now() \
             WHERE id = $4 AND provider = $5 AND provider_account_id = $6 \
             AND ($7 OR provider_auth_generation IS NOT DISTINCT FROM $8) \
             AND ((provider_version = $9 AND provider_generation_digest = $10) \
                  OR (provider_version = $1 AND provider_generation_digest = $2))",
        )
        .bind(&meta.provider_version)
        .bind(&meta.provider_generation_digest)
        .bind(meta.provider_behavior.as_ref().map(serde_json::to_value).transpose()?)
        .bind(&meta.id)
        .bind(&meta.provider)
        .bind(meta.provider_account_id.as_str())
        .bind(meta.provider_account_id.is_default())
        .bind(meta.provider_auth_generation.map(i64::try_from).transpose()?)
        .bind(expected_target_version)
        .bind(expected_target_digest)
        .execute(&mut *tx)
        .await?;
        let applied = result.rows_affected() == 1;
        if applied {
            super::session_agents::mirror_pg(&mut tx, &meta.id).await?;
            let key = rollback_setting_key_for_session(&meta.id);
            sql::query("DELETE FROM settings WHERE key = $1")
                .bind(&key)
                .execute(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        Ok(applied)
    }
}

impl SqliteStorage {
    pub(super) async fn reload_provider_with_rollback(
        &self,
        meta: &SessionMeta,
        rollback_setting: Option<(&str, &serde_json::Value)>,
    ) -> Result<bool> {
        let prepared_setting = if let Some((key, value)) = rollback_setting {
            if !crate::model::settings_keys::is_persisted_setting_key(key) {
                return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                    key.to_owned(),
                )));
            }
            let mut value = value.clone();
            strip_nul(&mut value);
            Some((key, value))
        } else {
            None
        };
        let now_ms = Utc::now().timestamp_millis();
        let mut tx = sql::begin(&self.pool).await?;
        // A named session's write applies only while the row keeps the login
        // generation the Hub admitted it with, so a committed transition is
        // never overwritten. Other fields of the input are never persisted.
        let result = sql::query(
            "UPDATE sessions SET provider_version = ?1, provider_generation_digest = ?2, provider_behavior = ?3, status = ?6, updated_at_ms = ?4 WHERE id = ?5 \
             AND (?8 OR provider_auth_generation IS ?7)",
        )
        .bind(&meta.provider_version)
        .bind(&meta.provider_generation_digest)
        .bind(meta.provider_behavior.as_ref().map(serde_json::to_value).transpose()?)
        .bind(now_ms)
        .bind(&meta.id)
        .bind(status_to_str(meta.status))
        .bind(meta.provider_auth_generation.map(i64::try_from).transpose()?)
        .bind(meta.provider_account_id.is_default())
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 && !meta.provider_account_id.is_default() {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        if result.rows_affected() == 1 {
            super::session_agents::mirror_sqlite(&mut tx, &meta.id).await?;
        }
        if let Some((key, value)) = prepared_setting {
            sql::query(
                "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
                 updated_at_ms = excluded.updated_at_ms",
            )
            .bind(key)
            .bind(&value)
            .bind(now_ms)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPSERT SQLite Hub setting {key}"))?;
        }
        sql::commit(tx).await?;
        Ok(true)
    }

    pub(super) async fn mark_reload_stop_attempted(
        &self,
        session_id: &str,
        rollback_key: &str,
        expected_operation_id: &str,
        expected_target_version: &str,
        expected_target_digest: &str,
        rollback_value: &serde_json::Value,
    ) -> Result<bool> {
        if !crate::model::settings_keys::is_persisted_setting_key(rollback_key) {
            return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                rollback_key.to_owned(),
            )));
        }
        let mut next_value = rollback_value.clone();
        strip_nul(&mut next_value);
        let now_ms = Utc::now().timestamp_millis();
        let mut tx =
            sql::immediate(&self.pool, "provider_reload::mark_reload_stop_attempted").await?;
        let session_row: Option<(String, String)> = sql::query_as(
            "SELECT COALESCE(provider_version, ''), COALESCE(provider_generation_digest, '') \
             FROM sessions WHERE id = ?1",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?;
        if session_row.as_ref().is_none_or(|(ver, dig)| {
            ver != expected_target_version || dig != expected_target_digest
        }) {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        let existing: Option<serde_json::Value> =
            sql::query_scalar("SELECT value FROM settings WHERE key = ?1")
                .bind(rollback_key)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(existing) = existing else {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        };
        if !can_advance_stop_attempted_setting(
            &existing,
            expected_operation_id,
            expected_target_version,
            expected_target_digest,
            &next_value,
        ) {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        let updated =
            sql::query("UPDATE settings SET value = ?2, updated_at_ms = ?3 WHERE key = ?1")
                .bind(rollback_key)
                .bind(&next_value)
                .bind(now_ms)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("CAS UPDATE SQLite Hub setting {rollback_key}"))?;
        if updated.rows_affected() != 1 {
            let _ = sql::rollback(tx).await;
            return Ok(false);
        }
        sql::commit(tx).await?;
        Ok(true)
    }

    pub(super) async fn session_provider_release(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, String, Option<u64>)>> {
        let row: Option<(String, String, Option<i64>)> = sql::query_as(
            "SELECT COALESCE(provider_version, ''), COALESCE(provider_generation_digest, ''), \
             provider_auth_generation FROM sessions WHERE id = ?1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(version, digest, auth_gen)| {
            (
                version,
                digest,
                auth_gen.and_then(|g| u64::try_from(g).ok()),
            )
        }))
    }

    pub(super) async fn session_provider_reload_state(
        &self,
        session_id: &str,
        rollback_key: &str,
    ) -> Result<Option<(String, String, Option<u64>, Option<serde_json::Value>)>> {
        let mut tx = sql::begin(&self.pool).await?;
        let row: Option<(String, String, Option<i64>)> = sql::query_as(
            "SELECT COALESCE(provider_version, ''), COALESCE(provider_generation_digest, ''), \
             provider_auth_generation FROM sessions WHERE id = ?1",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((version, digest, auth_gen)) = row else {
            sql::commit(tx).await?;
            return Ok(None);
        };
        let setting: Option<serde_json::Value> =
            sql::query_scalar("SELECT value FROM settings WHERE key = ?1")
                .bind(rollback_key)
                .fetch_optional(&mut *tx)
                .await?;
        sql::commit(tx).await?;
        Ok(Some((
            version,
            digest,
            auth_gen.and_then(|g| u64::try_from(g).ok()),
            setting,
        )))
    }

    pub(super) async fn rollback_provider_reload(
        &self,
        meta: &SessionMeta,
        expected_target_version: &str,
        expected_target_digest: &str,
    ) -> Result<bool> {
        let mut tx = sql::begin(&self.pool).await?;
        let result = sql::query(
            "UPDATE sessions SET provider_version = ?1, provider_generation_digest = ?2, provider_behavior = ?3, updated_at_ms = ?4 \
             WHERE id = ?5 AND provider = ?6 AND provider_account_id = ?7 \
             AND (?8 OR provider_auth_generation IS ?9) \
             AND ((provider_version = ?10 AND provider_generation_digest = ?11) \
                  OR (provider_version = ?1 AND provider_generation_digest = ?2))",
        )
        .bind(&meta.provider_version)
        .bind(&meta.provider_generation_digest)
        .bind(meta.provider_behavior.as_ref().map(serde_json::to_value).transpose()?)
        .bind(Utc::now().timestamp_millis())
        .bind(&meta.id)
        .bind(&meta.provider)
        .bind(meta.provider_account_id.as_str())
        .bind(meta.provider_account_id.is_default())
        .bind(meta.provider_auth_generation.map(i64::try_from).transpose()?)
        .bind(expected_target_version)
        .bind(expected_target_digest)
        .execute(&mut *tx)
        .await?;
        let applied = result.rows_affected() == 1;
        if applied {
            super::session_agents::mirror_sqlite(&mut tx, &meta.id).await?;
            let key = rollback_setting_key_for_session(&meta.id);
            sql::query("DELETE FROM settings WHERE key = ?1")
                .bind(&key)
                .execute(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        Ok(applied)
    }
}

#[tokio::test]
async fn reload_stop_behind_writer() -> Result<()> {
    use crate::store::fixtures::{behind_writer, session};
    let dir = tempfile::tempdir()?;
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("main.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().into()).await?;
    store.migrate().await?;
    let mut meta = session("s");
    meta.provider_version = "v".into();
    meta.provider_generation_digest = "d".into();
    store.insert_session(&meta).await?;
    let key = rollback_setting_key_for_session("s");
    let mut state =
        serde_json::json!({"target_version":"v","target_digest":"d","operation_id":"op"});
    store.put_setting(&key, &state).await?;
    state["phase"] = "stop_attempted".into();
    state["stop_command_id"] = "stop".into();
    let change = store.mark_reload_stop_attempted("s", &key, "op", "v", "d", &state);
    assert!(behind_writer(&store, change).await?);
    assert_eq!(store.get_setting(&key).await?, Some(state));
    Ok(())
}
