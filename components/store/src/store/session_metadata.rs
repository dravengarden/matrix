use super::{Result, SessionMeta, Status, Store, origin_to_str, strip_nul};
use crate::store::observed_sql as sql;

/// The auth-disabled principal exists only in the session policy snapshot.
/// Keep every real user ID subject to the users foreign key.
pub(super) fn session_owner_fk(owner: Option<&str>) -> Option<&str> {
    owner.filter(|id| *id != "local")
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
        let db = self.sqlite();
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
        let mut ids: Vec<String> = {
            let db = self.sqlite();
            sql::query_scalar(query).fetch_all(&db.pool).await?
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
        {
            let backend = self.sqlite();

            sql::query(sql).execute(&backend.pool).await?;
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
        {
            let backend = self.sqlite();

            backend
                .update_session_usage(session_id, value.as_ref())
                .await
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
        {
            let backend = self.sqlite();
            backend
                .clear_conversation_inner(self, session_id, None, fence, &[])
                .await
                .map(|_| ())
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
        let merged = {
            let backend = self.sqlite();

            backend
                .clear_conversation_inner(self, session_id, Some(calls_before_ms), fence, &also)
                .await?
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
        {
            let backend = self.sqlite();

            backend.apply_session_metadata_batch(&prepared).await
        }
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
