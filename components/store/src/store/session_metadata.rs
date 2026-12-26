use super::*;
use crate::store::observed_sql as sql;

/// The auth-disabled principal exists only in the session policy snapshot.
/// Keep every real user ID subject to the users foreign key.
pub(super) fn session_owner_fk(owner: Option<&str>) -> Option<&str> {
    owner.filter(|id| *id != "local")
}

impl SessionRow {
    pub(super) fn into_meta(
        self,
        account_id: crate::provider_account::ProviderAccountId,
    ) -> SessionMeta {
        let last_usage = decode_last_usage(self.last_usage, &self.id);
        let provider_behavior = decode_provider_behavior(self.provider_behavior, &self.id);
        SessionMeta {
            active_agent_no: u32::try_from(self.active_agent_no).unwrap_or(1),
            agent_count: u32::try_from(self.agent_count).unwrap_or(1).max(1),
            continued_from: None,
            handoff_resumed: false,
            forked_from: None,
            parent_session_id: None,
            sidebar_parent_id: None,
            trashed_with: None,
            trash_kept: false,
            parent_relation: None,
            delegation_task_id: None,
            startup_failed: false,
            history_unavailable: None,
            sidebar_detached: false,
            trigger: None,
            id: self.id,
            created_at_ms: Some(self.created_at_ms),
            provider: self.provider,
            provider_version: self.provider_version,
            provider_generation_digest: self.provider_generation_digest,
            provider_auth_generation: self
                .provider_auth_generation
                .and_then(|value| u64::try_from(value).ok()),
            provider_account_id: account_id,
            provider_behavior,
            machine_id: self.machine_id,
            workspace_id: self.workspace_id,
            workspace_name: self.workspace_name,
            workspace_source_path: self.workspace_source_path,
            execution_binding: self
                .execution_binding
                .map(crate::execution_environment::ExecutionBinding::from_record),
            cwd: self.cwd,
            title: self.title,
            status: status_from_str(&self.status),
            origin: origin_from_str(&self.origin),
            agent_session_id: self.agent_session_id,
            // Restored from the durable baseline — a system session stays
            // view-only across a daemon restart.
            system: self.system,
            subagent_parent_id: None,
            subagent_policy: None,
            swarm_id: None,
            swarm_coordinator_id: None,
            swarm_member_id: None,
            swarm_member_name: None,
            swarm_policy: None,
            workflow_id: None,
            workflow_parent_id: None,
            workflow_agent_id: None,
            workflow_agent_policy: None,
            // Transient — the manual pause is in-memory only (not persisted), so a
            // restored session always comes back un-paused.
            paused: false,
            closing: false,
            // The last usage the agent reported survives a Controller restart:
            // a dormant session has no worker to re-report it, so the composer
            // keeps the recorded reading until a live worker reports again.
            context_used: last_usage.as_ref().map_or(0, |usage| usage.used),
            context_size: last_usage.as_ref().map_or(0, |usage| usage.size),
            usage: last_usage,
            awaiting: None,
            attention: crate::model::SessionAttention::default(),
            background_tasks: 0,
            passive_background_tasks: 0,
            worker_pinned: false,
            supports_current_turn: false,
            btw: None,
            wrap_up_steering: false,
            recoverable_live_worker: false,
            provider_update: None,
            provider_update_available: None,
            resource_wait: None,
            resource_wait_kind: None,
            resource_wait_action: None,
            // Derived from restored drafts in `session_list`, not stored here.
            next_schedule_ms: None,
            owner_user_id: self.owner_user_id,
            owner_username: self.owner_username,
            trashed_at_ms: self.trashed_at_ms,
        }
    }
}

/// Decode a session's persisted `last_usage`, degrading a malformed or legacy
/// value to "not reported" so one bad row never blocks the restore.
pub fn decode_last_usage(
    value: Option<serde_json::Value>,
    session_id: &str,
) -> Option<crate::agent_model::SessionUsage> {
    let value = value.filter(|value| !value.is_null())?;
    match serde_json::from_value(value) {
        Ok(usage) => Some(usage),
        Err(error) => {
            tracing::warn!(%error, session = %session_id, "ignoring undecodable last_usage");
            None
        }
    }
}

/// The behavior in this text. One that is no JSON becomes a value that is no
/// behavior either.
pub fn stored_behavior(text: &[u8]) -> serde_json::Value {
    serde_json::from_slice(text).unwrap_or(serde_json::Value::Bool(false))
}

/// Without its behavior a session is not launched, and what its worker reports
/// does not count. The line has no content of the value.
pub fn decode_provider_behavior(
    value: Option<serde_json::Value>,
    session_id: &str,
) -> Option<cowboy_provider_sdk::ProviderBehaviorContract> {
    let behavior = serde_json::from_value(value.filter(|value| !value.is_null())?).ok();
    if behavior.is_none() {
        tracing::error!(session = %session_id, "the stored Provider behavior cannot be read");
    }
    behavior
}

/// Whether there is a behavior that `decode_provider_behavior` cannot read.
#[must_use]
pub fn is_behavior_unreadable(value: Option<&serde_json::Value>) -> bool {
    use serde::Deserialize as _;
    value.filter(|value| !value.is_null()).is_some_and(|value| {
        cowboy_provider_sdk::ProviderBehaviorContract::deserialize(value).is_err()
    })
}

impl Store {
    /// Mobile review documents and their owners in one committed SQLite snapshot.
    ///
    /// # Errors
    /// Returns an error outside SQLite or if the query fails. Return raw bytes
    /// so a single invalid document cannot abort decoding the other rows.
    pub async fn committed_reviews(&self) -> Result<Vec<(String, Option<String>, Vec<u8>)>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            anyhow::bail!("edge review reader requires SQLite");
        };
        Ok(sql::query_as(
            "SELECT id, COALESCE(owner_user_id, CASE WHEN required_policy_schema=1
             THEN 'local' END), CAST(mobile_review_state AS BLOB) FROM sessions WHERE deleted_at_ms IS NULL",
        )
        .fetch_all(&db.pool)
        .await?)
    }

    /// Existing identities that must not be reissued by random session
    /// allocation. This includes durable preparations/receipts and retained
    /// history which may not have a live `sessions` row after restart.
    pub async fn retained_session_ids(&self) -> Result<Vec<String>> {
        let query = "SELECT id FROM sessions \
                     UNION SELECT destination_session_id FROM session_duplicate_receipts \
                     UNION SELECT source_session_id FROM session_duplicate_receipts \
                     UNION SELECT substr(key, 14) FROM settings WHERE key LIKE 'session_fork:%' \
                     UNION SELECT session_id FROM turn_cache_facts \
                     UNION SELECT session_id FROM session_cache_events \
                     UNION SELECT child_session_id FROM managed_agent_calls \
                     UNION SELECT child_session_id FROM subagent_sessions \
                     UNION SELECT session_id FROM swarm_members \
                     UNION SELECT session_id FROM workflow_agents \
                     UNION SELECT child_session_id FROM session_lineage_edges \
                     UNION SELECT parent_session_id FROM session_lineage_edges \
                     UNION SELECT source_session_id FROM archived_lineage_segments \
                     UNION SELECT session_id FROM session_experiment_assignments";
        let mut ids: Vec<String> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_scalar(query).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_scalar(query).fetch_all(&db.pool).await?,
        };
        ids.extend(self.eval_ledger_session_ids().await?);
        ids.extend(self.moved_child_sessions().await?);
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// The sessions of moved calls and workflows. Those of the old rows stay too.
    async fn moved_child_sessions(&self) -> Result<Vec<String>> {
        use super::{managed_calls::ledger as calls, workflows::ledger as workflows};
        let mut ids = Vec::new();
        if let Some(home) = self.stay::<calls::CallTables>().await?.home() {
            let read = home.read::<calls::CallTables, _>(calls::reads::children);
            ids.extend(read.await?);
        }
        if let Some(home) = self.stay::<workflows::WorkflowTables>().await?.home() {
            let read = home.read::<workflows::WorkflowTables, _>(workflows::agent_sessions);
            ids.extend(read.await?);
        }
        Ok(ids)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn execute_sql_for_test(&self, sql: &str) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(backend) => {
                sql::query(sql).execute(&backend.pool).await?;
            }
            StorageBackend::Sqlite(backend) => {
                sql::query(sql).execute(&backend.pool).await?;
            }
        }
        Ok(())
    }

    /// Persist the session's last agent-reported context usage (`None` clears
    /// it). A display snapshot only: it is not activity and never touches the
    /// session's `updated_at`.
    pub async fn update_session_usage(
        &self,
        session_id: &str,
        usage: Option<&crate::agent_model::SessionUsage>,
    ) -> Result<()> {
        let value = usage.map(serde_json::to_value).transpose()?;
        match &self.backend {
            StorageBackend::Postgres(backend) => {
                backend
                    .update_session_usage(session_id, value.as_ref())
                    .await
            }
            StorageBackend::Sqlite(backend) => {
                backend
                    .update_session_usage(session_id, value.as_ref())
                    .await
            }
        }
    }
}

/// Clear conversation's restart fence: the discarded native ids under their
/// registered setting key. Written with the native id's removal.
pub type ClearFence<'a> = (&'a str, &'a serde_json::Value);

/// Marks a store error COMMIT itself returned: the transaction may have
/// committed (its reply was lost) or not. Every error before COMMIT is
/// definite: the transaction rolled back.
#[derive(Debug, Clone, Copy)]
pub struct CommitUnconfirmed;

impl std::fmt::Display for CommitUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the commit was sent but its outcome was not confirmed")
    }
}

/// Whether `error` came from COMMIT ([`CommitUnconfirmed`]): only then may
/// the failed write have committed.
#[must_use]
pub fn is_commit_unconfirmed(error: &anyhow::Error) -> bool {
    error.downcast_ref::<CommitUnconfirmed>().is_some()
}

fn checked_fence(fence: Option<ClearFence<'_>>) -> Result<Option<(&str, serde_json::Value)>> {
    fence
        .map(|(key, value)| {
            if !crate::model::settings_keys::is_persisted_setting_key(key) {
                return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                    key.to_owned(),
                )));
            }
            let mut value = value.clone();
            strip_nul(&mut value);
            Ok((key, value))
        })
        .transpose()
}

impl Store {
    /// Forget the session's native id and record its fence in one transaction,
    /// so neither persists without the other (context renewal, fork reset).
    pub async fn clear_agent_session_id(
        &self,
        session_id: &str,
        fence_key: &str,
        fence: &serde_json::Value,
    ) -> Result<()> {
        let fence = checked_fence(Some((fence_key, fence)))?;
        let fence = fence.as_ref().map(|(key, value)| (*key, value));
        match &self.backend {
            StorageBackend::Postgres(backend) => backend
                .clear_conversation_inner(self, session_id, None, fence, &[])
                .await
                .map(|_| ()),
            StorageBackend::Sqlite(backend) => backend
                .clear_conversation_inner(self, session_id, None, fence, &[])
                .await
                .map(|_| ()),
        }
    }

    /// Clear conversation as one transaction: delete the transcript and its
    /// projections, archive old Calls, with `fence` forget the native id and
    /// record the fence, and with `turn_lost` record that the call budget's
    /// owner turn went with the transcript. A failure keeps the transcript and
    /// the context.
    pub async fn clear_conversation(
        &self,
        session_id: &str,
        calls_before_ms: i64,
        fence: Option<ClearFence<'_>>,
        turn_lost: Option<ClearFence<'_>>,
        cleared_worker: Option<ClearFence<'_>>,
    ) -> Result<Option<serde_json::Value>> {
        let _changing = self.rebuilding(session_id);
        let fence = checked_fence(fence)?;
        let fence = fence.as_ref().map(|(key, value)| (*key, value));
        let turn_lost = checked_fence(turn_lost)?;
        let cleared_worker = checked_fence(cleared_worker)?;
        let also: Vec<ClearFence<'_>> = turn_lost
            .iter()
            .chain(&cleared_worker)
            .map(|(key, value)| (*key, value))
            .collect();
        let merged = match &self.backend {
            StorageBackend::Postgres(backend) => {
                backend
                    .clear_conversation_inner(self, session_id, Some(calls_before_ms), fence, &also)
                    .await?
            }
            StorageBackend::Sqlite(backend) => {
                backend
                    .clear_conversation_inner(self, session_id, Some(calls_before_ms), fence, &also)
                    .await?
            }
        };
        // A cleared session no longer shows what it was forked from. The store
        // queue must not wait for the ledger here.
        let (store, fork) = (self.clone(), session_id.to_owned());
        tokio::spawn(async move {
            if let Err(error) = store.finish_work_clears(Some(&fork)).await {
                // The note stays for the next sweep or start.
                tracing::warn!(
                    error = format!("{error:#}"),
                    "a Clear has not reached the ledger"
                );
            }
            store.release_fork_rows(Some(&fork)).await;
        });
        Ok(merged)
    }
}

impl PostgresStorage {
    /// `transcript`: delete it, archiving Calls created before this time.
    /// `also`: further settings written in the same transaction. An error
    /// from COMMIT is marked [`CommitUnconfirmed`].
    async fn clear_conversation_inner(
        &self,
        store: &crate::store::Store,
        session_id: &str,
        transcript: Option<i64>,
        fence: Option<ClearFence<'_>>,
        also: &[ClearFence<'_>],
    ) -> Result<Option<serde_json::Value>> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (mut tx, prepared) = Box::pin(crate::store::eval_sources::pre_delete::begin_clear_pg(
            store,
            &self.pool,
            session_id,
            transcript.is_some(),
        ))
        .await?;
        let merged = if let Some((key, proposed)) = fence {
            // Serialize native-root reads with advance and projection writers;
            // use the same session-first lock as lineage and widget writers.
            sql::query("SELECT id FROM sessions WHERE id=$1 FOR UPDATE")
                .bind(session_id)
                .fetch_optional(&mut *tx)
                .await?;
            Some(
                crate::store::session_agents::merge_clear_fence_pg(
                    &mut tx,
                    session_id,
                    key,
                    proposed,
                    transcript.is_some(),
                )
                .await?,
            )
        } else {
            None
        };
        let fence = fence
            .zip(merged.as_ref())
            .map(|((key, _), value)| (key, value));
        crate::store::native_conversation_purges::writers::enqueue_released_on_clear_pg(
            &mut tx,
            session_id,
            transcript.is_some(),
            fence.is_some(),
            prepared.children(),
            now_ms,
        )
        .await?;
        if let Some(calls_before_ms) = transcript {
            session_lineage::seal_lineage_on_clear_pg(&mut tx, session_id).await?;
            turn_cache_facts::project_missing_for_session_pg(&mut tx, session_id).await?;
            sql::query("DELETE FROM events WHERE session_id = $1")
                .bind(session_id)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("DELETE events for {session_id}"))?;
            session_widgets::clear_transcript_projections_pg(&mut tx, session_id).await?;
            // Archive old Calls while keeping unconfirmed opted-in notices visible.
            managed_calls::clear_calls_on_transcript_clear_pg(&mut tx, session_id, calls_before_ms)
                .await?;
            background_commands::clear_on_transcript_clear_pg(&mut tx, session_id, now_ms).await?;
            subagents::clear_on_transcript_clear_pg(&mut tx, session_id, now_ms).await?;
            workflows::clear_on_transcript_clear_pg(&mut tx, session_id, now_ms).await?;
        }
        for (key, value) in fence.into_iter().chain(also.iter().copied()) {
            sql::query(
                "INSERT INTO settings(key, value, updated_at) VALUES ($1, $2, now()) \
                 ON CONFLICT (key) DO UPDATE SET value = $2, updated_at = now()",
            )
            .bind(key)
            .bind(value)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPSERT Hub setting {key}"))?;
        }
        if fence.is_some() {
            sql::query(
                "UPDATE sessions SET agent_session_id = NULL, updated_at = now() WHERE id = $1",
            )
            .bind(session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPDATE session agent_session_id {session_id}"))?;
            crate::store::session_agents::mirror_pg(&mut tx, session_id).await?;
        }
        sql::commit(tx).await.context(CommitUnconfirmed)?;
        Ok(merged)
    }

    pub async fn update_session_usage(
        &self,
        session_id: &str,
        usage: Option<&serde_json::Value>,
    ) -> Result<()> {
        let mut usage = usage.cloned();
        if let Some(value) = usage.as_mut() {
            strip_nul(value);
        }
        sql::query("UPDATE sessions SET last_usage = $1 WHERE id = $2")
            .bind(usage)
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE session last_usage {session_id}"))?;
        Ok(())
    }

    /// Persist the latest agent-advertised config options. This is a display
    /// snapshot, not the source of the user's selected values.
    pub async fn update_config_options(
        &self,
        session_id: &str,
        options: &serde_json::Value,
    ) -> Result<()> {
        let mut options = options.clone();
        strip_nul(&mut options);
        sql::query("UPDATE sessions SET config_options = $1, updated_at = now() WHERE id = $2")
            .bind(options)
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE session config_options {session_id}"))?;
        Ok(())
    }
}

/// Explicit three-state update for nullable session metadata columns:
/// leave the column untouched, clear it to SQL `NULL`, or set a value.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub enum NullableFieldUpdate<T> {
    #[default]
    Unchanged,
    Set(Option<T>),
}

impl<T> NullableFieldUpdate<T> {
    pub const fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }

    pub fn as_update(&self) -> (bool, Option<&T>) {
        match self {
            Self::Unchanged => (false, None),
            Self::Set(value) => (true, value.as_ref()),
        }
    }
}

/// Coalesced per-session metadata updates applied together in one transaction.
///
/// Only updated fields are written. `last_usage` is a display snapshot and
/// never bumps `updated_at` / `updated_at_ms`; the other fields do.
#[derive(Debug, Clone, Default)]
pub struct SessionMetadataBatchEntry {
    pub session_id: String,
    pub status: Option<Status>,
    pub agent_session_id: NullableFieldUpdate<String>,
    pub config_options: Option<serde_json::Value>,
    pub last_usage: NullableFieldUpdate<crate::agent_model::SessionUsage>,
}

pub(super) struct PreparedMetadataEntry {
    pub session_id: String,
    pub status: Option<Status>,
    pub agent_session_id: NullableFieldUpdate<String>,
    pub config_options: Option<serde_json::Value>,
    pub last_usage: NullableFieldUpdate<serde_json::Value>,
}

impl SessionMetadataBatchEntry {
    pub const fn is_empty(&self) -> bool {
        self.status.is_none()
            && self.agent_session_id.is_unchanged()
            && self.config_options.is_none()
            && self.last_usage.is_unchanged()
    }

    fn prepare(&self) -> Result<PreparedMetadataEntry> {
        let config_options = self.config_options.clone().map(|mut value| {
            strip_nul(&mut value);
            value
        });
        let last_usage = match &self.last_usage {
            NullableFieldUpdate::Unchanged => NullableFieldUpdate::Unchanged,
            NullableFieldUpdate::Set(Some(usage)) => {
                let mut value = serde_json::to_value(usage)?;
                strip_nul(&mut value);
                NullableFieldUpdate::Set(Some(value))
            }
            NullableFieldUpdate::Set(None) => NullableFieldUpdate::Set(None),
        };
        let agent_session_id = match &self.agent_session_id {
            NullableFieldUpdate::Set(Some(id)) if id.contains('\0') => {
                tracing::warn!(
                    session = %self.session_id,
                    "skipping malformed agent_session_id containing NUL byte in metadata batch"
                );
                NullableFieldUpdate::Unchanged
            }
            other => other.clone(),
        };
        Ok(PreparedMetadataEntry {
            session_id: self.session_id.clone(),
            status: self.status,
            agent_session_id,
            config_options,
            last_usage,
        })
    }
}

impl Store {
    /// Apply a batch of coalesced per-session metadata updates in a single
    /// database transaction.
    pub async fn apply_session_metadata_batch(
        &self,
        entries: &[SessionMetadataBatchEntry],
    ) -> Result<()> {
        let mut prepared = Vec::with_capacity(entries.len());
        for entry in entries {
            if !entry.is_empty() {
                let entry = entry.prepare()?;
                if entry.status.is_some()
                    || !entry.agent_session_id.is_unchanged()
                    || entry.config_options.is_some()
                    || !entry.last_usage.is_unchanged()
                {
                    prepared.push(entry);
                }
            }
        }
        if prepared.is_empty() {
            return Ok(());
        }
        prepared.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        match &self.backend {
            StorageBackend::Postgres(backend) => {
                backend.apply_session_metadata_batch(&prepared).await
            }
            StorageBackend::Sqlite(backend) => {
                backend.apply_session_metadata_batch(&prepared).await
            }
        }
    }
}

impl PostgresStorage {
    pub(super) async fn apply_session_metadata_batch(
        &self,
        entries: &[PreparedMetadataEntry],
    ) -> Result<()> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut tx = sql::begin(&self.pool).await?;
        for entry in entries {
            let has_status = entry.status.is_some();
            let status = entry.status.map(status_to_str);
            let (has_agent, agent) = entry.agent_session_id.as_update();
            let agent = agent.map(String::as_str);
            if has_agent {
                crate::store::native_conversation_purges::writers::track_agent_session_id_change_pg(
                    &mut tx,
                    &entry.session_id,
                    agent,
                    now_ms,
                )
                .await?;
            }
            let has_options = entry.config_options.is_some();
            let options = entry.config_options.as_ref();
            let (has_usage, usage) = entry.last_usage.as_update();
            sql::query(
                "UPDATE sessions                  SET status = CASE WHEN $2 THEN $3 ELSE status END,                      agent_session_id = CASE WHEN $4 THEN $5 ELSE agent_session_id END,                      config_options = CASE WHEN $6 THEN $7 ELSE config_options END,                      last_usage = CASE WHEN $8 THEN $9 ELSE last_usage END,                      updated_at = CASE WHEN ($2 OR $4 OR $6) THEN now() ELSE updated_at END                  WHERE id = $1",
            )
            .bind(&entry.session_id)
            .bind(has_status)
            .bind(status)
            .bind(has_agent)
            .bind(agent)
            .bind(has_options)
            .bind(options)
            .bind(has_usage)
            .bind(usage)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPDATE session metadata batch {}", entry.session_id))?;
            crate::store::session_agents::mirror_pg(&mut tx, &entry.session_id).await?;
        }
        sql::commit(tx).await?;
        Ok(())
    }
}

/// Terminal primary-key conflict when `insert_session` encounters an existing
/// session row whose creation identity differs from the incoming intent.
#[derive(Debug, Clone)]
pub struct SessionInsertConflictError(pub String);

impl std::fmt::Display for SessionInsertConflictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionInsertConflictError {}

/// Terminal validation error when a caller attempts to persist a Hub setting
/// key outside `model::settings_keys`.
#[derive(Debug, Clone)]
pub struct UnsupportedSettingKeyError(pub String);

impl std::fmt::Display for UnsupportedSettingKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unsupported Hub setting: {}", self.0)
    }
}

impl std::error::Error for UnsupportedSettingKeyError {}

/// Returns `true` only for genuinely transient database/transport faults that
/// may succeed on retry (connection drops, pool timeouts, SQLite busy/locked,
/// PostgreSQL serialization/deadlock/shutdown/resource pressure). Deterministic
/// errors such as decode failures, `RowNotFound`, constraint violations, or
/// non-`sqlx` domain validation errors return `false`.
#[must_use]
pub fn is_transient_store_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let Some(sqlx_error) = cause.downcast_ref::<sqlx::Error>() else {
            return false;
        };
        match sqlx_error {
            sqlx::Error::Io(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::Tls(_)
            | sqlx::Error::Protocol(_)
            | sqlx::Error::WorkerCrashed => true,
            sqlx::Error::Database(db) => db.code().as_deref().is_some_and(|code| {
                if code.len() == 5 {
                    matches!(
                        code,
                        "08000"
                            | "08003"
                            | "08006"
                            | "25006"
                            | "40001"
                            | "40P01"
                            | "53100"
                            | "53200"
                            | "53300"
                            | "53400"
                            | "55P03"
                            | "57014"
                            | "57P01"
                            | "57P02"
                            | "57P03"
                            | "58030"
                    )
                } else {
                    code.parse::<u32>()
                        .is_ok_and(|n| matches!(n & 0xff, 5 | 6 | 7 | 8 | 10 | 13 | 14 | 15))
                }
            }),
            _ => false,
        }
    })
}

/// Returns `true` when an admission-path store error should be retried as a
/// transient/global database fault rather than treated as a definitive session
/// mismatch. Non-`sqlx` domain errors (`invalid_native_generation`,
/// `portable_key_unavailable`, binding changes) and positively deterministic
/// `sqlx` errors (`RowNotFound`, decode/type errors, terminal constraint
/// violations) return `false`; all other `sqlx` errors (including unclassified
/// global DB faults such as `57P04`, `XX000`, `SQLITE_CORRUPT`, or trigger
/// aborts) fail closed by retrying without acknowledging runtime events.
#[must_use]
pub fn is_retryable_native_store_error(error: &anyhow::Error) -> bool {
    if is_terminal_store_write_error(error) || is_foreign_key_violation_error(error) {
        return false;
    }
    let mut saw_sqlx = false;
    for cause in error.chain() {
        let Some(sqlx_error) = cause.downcast_ref::<sqlx::Error>() else {
            continue;
        };
        saw_sqlx = true;
        if matches!(
            sqlx_error,
            sqlx::Error::RowNotFound
                | sqlx::Error::ColumnNotFound(_)
                | sqlx::Error::ColumnIndexOutOfBounds { .. }
                | sqlx::Error::ColumnDecode { .. }
                | sqlx::Error::Decode(_)
                | sqlx::Error::TypeNotFound { .. }
        ) {
            return false;
        }
    }
    saw_sqlx
}

/// Returns `true` only for foreign-key constraint violations (PostgreSQL
/// `23503`, SQLite `787` / `SQLITE_CONSTRAINT_FOREIGNKEY`). Unlike terminal
/// validation errors, a brief out-of-band session-insert race may resolve on
/// retry, while a permanently deleted session remains poisoned across bounded
/// drain cycles.
#[must_use]
pub fn is_foreign_key_violation_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let Some(sqlx::Error::Database(db)) = cause.downcast_ref::<sqlx::Error>() else {
            return false;
        };
        db.is_foreign_key_violation()
            || db
                .code()
                .as_deref()
                .is_some_and(|code| matches!(code, "23503" | "787"))
    })
}

/// Returns `true` for deterministic store write errors that cannot succeed on
/// retry regardless of timing (unsupported setting keys, primary-key identity
/// conflicts, CHECK/NOT NULL/UNIQUE violations, PostgreSQL class-22 data
/// exceptions). Foreign-key violations (`23503` / SQLite `787`) are excluded so
/// brief out-of-band session-insert races can still recover within the bounded
/// non-transient retry budget.
#[must_use]
pub fn is_terminal_store_write_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        if cause.is::<SessionInsertConflictError>()
            || cause.is::<UnsupportedSettingKeyError>()
            || cause.is::<super::native_conversation_purges::NativeConversationPurgeConflictError>()
        {
            return true;
        }
        let Some(sqlx::Error::Database(db)) = cause.downcast_ref::<sqlx::Error>() else {
            return false;
        };
        if db.is_unique_violation() || db.is_check_violation() {
            return true;
        }
        db.code().as_deref().is_some_and(|code| {
            if code.len() == 5 {
                code.starts_with("22") || code == "23502"
            } else {
                matches!(code, "275" | "1299" | "1555" | "2067")
            }
        })
    })
}

pub(super) type CreationIdentityRow = (
    String,
    String,
    String,
    String,
    bool,
    Option<String>,
    Option<serde_json::Value>,
    String,
);

pub(super) fn creation_identity_matches(meta: &SessionMeta, row: &CreationIdentityRow) -> bool {
    let expected_binding = meta
        .execution_binding
        .as_ref()
        .map(crate::execution_environment::ExecutionBinding::record);
    row.0 == meta.provider
        && row.1 == meta.machine_id
        && row.3 == origin_to_str(meta.origin)
        && row.4 == meta.system
        && row.5 == meta.owner_user_id
        && ((row.2 == meta.cwd && row.6.as_ref() == expected_binding)
            || colocated_creation_finalized(meta, row))
        && row.7 == meta.provider_account_id.as_str()
}

/// An acknowledged preparation may overtake a retry of the original insert.
/// Only the exact successor of that inert creation record is the same session.
fn colocated_creation_finalized(meta: &SessionMeta, row: &CreationIdentityRow) -> bool {
    use crate::execution_environment::ExecutionBinding;
    let Some(pending) = meta
        .execution_binding
        .as_ref()
        .and_then(ExecutionBinding::colocated_pending)
    else {
        return false;
    };
    if meta.provider != "antigravity"
        || pending.session_id != meta.id
        || pending.machine_id != meta.machine_id
        || pending.account_id != meta.provider_account_id
        || meta.workspace_id.as_deref() != Some(&pending.workspace_id)
        || meta.workspace_source_path.as_deref() != Some(&pending.source_path)
        || pending.source_path != meta.cwd
    {
        return false;
    }
    row.6
        .as_ref()
        .and_then(|value| {
            serde_json::from_value::<crate::execution_environment::ColocatedBindingV1>(
                value.clone(),
            )
            .ok()
        })
        .is_some_and(|stored| {
            stored.pending == pending && stored.workspace.cwd == row.2 && stored.validate().is_ok()
        })
}

impl PostgresStorage {
    pub(super) async fn get_setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        if !crate::model::settings_keys::is_persisted_setting_key(key) {
            return Ok(None);
        }
        sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .with_context(|| format!("SELECT Hub setting {key}"))
    }

    pub(super) async fn insert_session_idempotent(&self, m: &SessionMeta) -> Result<()> {
        let _ = self
            .insert_session_idempotent_with_enrollment(m, None)
            .await?;
        Ok(())
    }

    pub(super) async fn insert_session_idempotent_with_enrollment(
        &self,
        m: &SessionMeta,
        enrollment: Option<&crate::store::experiments::SessionEnrollmentInput>,
    ) -> Result<Vec<crate::store::experiments::SessionExperimentAssignmentRecord>> {
        let mut tx = sql::begin(&self.pool).await?;
        let result = sql::query(
            "INSERT INTO sessions(id, provider, provider_version, provider_generation_digest, \
             provider_auth_generation, provider_behavior, machine_id, workspace_id, workspace_name, \
             workspace_source_path, cwd, title, origin, status, next_seq, system, owner_user_id, execution_binding, provider_account_id, created_at,required_policy_schema) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 0, $15, $16, $17, $18, COALESCE(to_timestamp($19::bigint::double precision / 1000), now()),(SELECT required_policy_schema FROM session_policy_intents WHERE session_id=$1)) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(&m.id)
        .bind(&m.provider)
        .bind(&m.provider_version)
        .bind(&m.provider_generation_digest)
        .bind(m.provider_auth_generation.and_then(|value| i64::try_from(value).ok()))
        .bind(
            m.provider_behavior
                .as_ref()
                .map(serde_json::to_value)
                .transpose()?,
        )
        .bind(&m.machine_id)
        .bind(m.workspace_id.as_deref())
        .bind(m.workspace_name.as_deref())
        .bind(m.workspace_source_path.as_deref())
        .bind(&m.cwd)
        .bind(strip_nul_str(&m.title))
        .bind(origin_to_str(m.origin))
        .bind(status_to_str(m.status))
        .bind(m.system)
        // The synthetic local principal has no users row. Its identity is
        // recorded by the policy intent and verified snapshot instead.
        .bind(crate::store::session_metadata::session_owner_fk(m.owner_user_id.as_deref()))
        .bind(m.execution_binding.as_ref().map(crate::execution_environment::ExecutionBinding::record))
        .bind(m.provider_account_id.as_str())
        .bind(m.created_at_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("INSERT session {}", m.id))?;
        if result.rows_affected() == 1 {
            crate::store::session_agents::mirror_pg(&mut tx, &m.id).await?;
            let assignments =
                crate::store::experiments::enroll_session_in_tx_pg(&mut tx, m, enrollment).await?;
            sql::commit(tx).await?;
            return Ok(assignments);
        }
        let existing: Option<CreationIdentityRow> = sql::query_as(
            "SELECT provider, machine_id, cwd, origin, system, COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END), \
             execution_binding, provider_account_id FROM sessions WHERE id = $1",
        )
        .bind(&m.id)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("verify existing session {}", m.id))?;
        if existing
            .as_ref()
            .is_some_and(|row| creation_identity_matches(m, row))
        {
            sql::commit(tx).await?;
            return Ok(Vec::new());
        }
        Err(anyhow::Error::new(SessionInsertConflictError(format!(
            "session {} already exists with a different creation identity",
            m.id
        ))))
    }
}

#[cfg(test)]
mod error_classification_tests {
    use super::*;

    #[test]
    fn native_admission_classifier_fails_closed_on_unclassified_sqlx_errors() {
        assert!(!is_retryable_native_store_error(&anyhow::anyhow!(
            "invalid_native_generation"
        )));
        assert!(!is_retryable_native_store_error(&anyhow::Error::new(
            UnsupportedSettingKeyError("bad.key".into())
        )));
        assert!(!is_retryable_native_store_error(&anyhow::Error::new(
            sqlx::Error::RowNotFound
        )));
        assert!(!is_retryable_native_store_error(&anyhow::Error::new(
            sqlx::Error::ColumnNotFound("col".into())
        )));
        assert!(is_retryable_native_store_error(&anyhow::Error::new(
            sqlx::Error::PoolClosed
        )));
        assert!(is_retryable_native_store_error(&anyhow::Error::new(
            sqlx::Error::Configuration("unclassified driver fault".into())
        )));
    }
}
