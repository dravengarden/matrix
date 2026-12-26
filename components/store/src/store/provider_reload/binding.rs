//! The binding of a session, read from the main Store. SQLite only.

use anyhow::{Context as _, Result, bail};
use serde_json::Value;
use sqlx::{Row as _, types::Json};

use crate::{
    model::settings_keys as keys,
    session_binding::{Binding, Release},
    store::{StorageBackend, Store, observed_sql as sql},
};

impl Store {
    /// `None` if there is no such session.
    pub async fn session_binding(&self, session: &str) -> Result<Option<Binding>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("a session's binding is read from SQLite only");
        };
        // One view of the row and its settings.
        let mut tx = sql::begin(&db.pool).await?;
        let row = sql::query(
            "SELECT provider_version,provider_generation_digest,provider_behavior,
                provider_auth_generation,execution_binding,cwd,agent_session_id,
                colocated_failure,colocated_request_id,
                coalesce((SELECT agent_no FROM session_agents a
                    WHERE a.session_id=s.id AND a.state='active'),1) AS agent_no
             FROM sessions s WHERE id=?1",
        )
        .bind(session)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("read the binding of {session}"))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let json = |name: &str| -> Result<Option<Value>> {
            let value: Option<Json<Value>> = row.try_get(name)?;
            Ok(value.map(|value| value.0))
        };
        let mut binding = Binding {
            agent_no: row.try_get("agent_no")?,
            release: Release {
                version: row.try_get("provider_version")?,
                digest: row.try_get("provider_generation_digest")?,
                behavior: json("provider_behavior")?,
            },
            auth_generation: row.try_get("provider_auth_generation")?,
            execution: json("execution_binding")?,
            cwd: row.try_get("cwd")?,
            native_id: row.try_get("agent_session_id")?,
            colocated_failure: json("colocated_failure")?,
            colocated_request: row.try_get("colocated_request_id")?,
            cleared_natives: None,
            reload_rollback: None,
            auth_recovery: None,
            update_when_idle: None,
            mcp: None,
        };
        for (prefix, place) in [
            (
                keys::SESSION_CLEARED_NATIVE_PREFIX,
                &mut binding.cleared_natives,
            ),
            (
                keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
                &mut binding.reload_rollback,
            ),
            (
                keys::SESSION_PROVIDER_AUTH_RECOVERY_PREFIX,
                &mut binding.auth_recovery,
            ),
            (
                keys::SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX,
                &mut binding.update_when_idle,
            ),
            (keys::SESSION_MCP_BINDINGS_PREFIX, &mut binding.mcp),
        ] {
            *place = sql::query_scalar("SELECT value FROM settings WHERE key=?1")
                .bind(format!("{prefix}{session}"))
                .fetch_optional(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        Ok(Some(binding))
    }
}

#[cfg(test)]
mod tests;
