//! Durable Controller-authoritative purge outbox for native conversation
//! artifacts (starting with Antigravity shared-home conversations and their
//! observed native subagents).
//!
//! A conversation is deleted only when its session is gone for good or its
//! owner cleared the session. One that was merely replaced (context renewal, a
//! resume that started anew) is registered as `deferred` and kept until then.
//! The claim decides this for every row, whatever queued it.
//!
//! Soft deletion (`delete_session`) NEVER enqueues purge work: recoverable
//! sessions remain owners until hard deletion (`purge_deleted`) removes the
//! row after retention, managed calls, and plugin uninstall operations settle.
//! Before dispatching deletion to a Machine, the Controller transactionally
//! claims the scoped UUID (`state = 'purging'`) while re-verifying all
//! surviving references (including soft-deleted sessions, unbackfilled legacy
//! `cowboy_subagent` events, staging forks whose destination does not yet
//! exist, active managed calls, and unfinished uninstalls). Reference writers
//! participate in the `'purging'` claim until the Machine's exact outcome is
//! reconciled.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};
use chrono::Utc;
use sha2::Digest as _;
use std::collections::BTreeSet;

use super::{StorageBackend, Store};
use crate::model::settings_keys::SESSION_FORK_PREFIX;

pub(in crate::store) mod children;
pub(in crate::store) mod queries;
pub(in crate::store) mod writers;

#[cfg(test)]
mod tests;

/// Default retention (days) for `completed` outbox rows.
pub const SETTLED_RETENTION_DAYS: i64 = 7;

/// Recheck interval (6 hours) for non-terminal `deferred` outbox rows.
pub const DEFERRED_RECHECK_MS: i64 = 6 * 60 * 60 * 1_000;

/// Lease duration (5 minutes) for an in-flight transactional `'purging'` claim.
/// If the Controller crashes mid-dispatch, the row remains `'purging'` (blocking
/// reference writers) and is picked up after lease expiry for idempotent
/// reconciliation with the same `operation_id`.
pub const PURGE_CLAIM_LEASE_MS: i64 = 5 * 60 * 1_000;

/// Terminal write conflict raised when a delayed metadata, event, subagent, or
/// fork write attempts to attach a native conversation UUID that is already
/// transactionally claimed for purge (`state = 'purging'`). Classified as a
/// terminal store write error so the global store writer isolates and drops
/// only the conflicting session's write instead of stalling unrelated sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConversationPurgeConflictError {
    pub native_conversation_id: String,
}

impl NativeConversationPurgeConflictError {
    #[must_use]
    pub fn new(native_conversation_id: impl Into<String>) -> Self {
        Self {
            native_conversation_id: native_conversation_id.into(),
        }
    }
}

impl std::fmt::Display for NativeConversationPurgeConflictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "native conversation {} is currently claimed for purge",
            self.native_conversation_id
        )
    }
}

impl std::error::Error for NativeConversationPurgeConflictError {}

/// Returns `true` when `error` is a typed [`NativeConversationPurgeConflictError`].
#[must_use]
pub fn is_native_conversation_purge_conflict(error: &anyhow::Error) -> bool {
    native_conversation_purge_conflict_id(error).is_some()
}

/// Returns the conflicting `native_conversation_id` when `error` carries a
/// typed [`NativeConversationPurgeConflictError`].
#[must_use]
pub fn native_conversation_purge_conflict_id(error: &anyhow::Error) -> Option<&str> {
    error.chain().find_map(|cause| {
        cause
            .downcast_ref::<NativeConversationPurgeConflictError>()
            .map(|conflict| conflict.native_conversation_id.as_str())
    })
}

/// Extract the canonical subagent conversation UUID from a transcript envelope
/// using the exact persisted `strip_nul`-normalized payload representation
/// checked by `upsert_event_batch`.
#[must_use]
pub fn envelope_subagent_child_uuid(env: &crate::model::Envelope) -> Option<String> {
    let mut payload = crate::persistence::persisted_event_payload(env).ok()?;
    crate::store::strip_nul(&mut payload);
    let update = payload.get("update")?;
    if update
        .get("sessionUpdate")
        .and_then(serde_json::Value::as_str)
        != Some(crate::transcript_anchors::SUBAGENT_UPDATE)
    {
        return None;
    }
    update
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .and_then(canonical_uuid)
}

/// Extract the canonical subagent conversation UUID from a transcript anchor
/// write when its key targets a subagent anchor.
#[must_use]
pub fn anchor_subagent_child_uuid(
    anchor: &crate::transcript_anchors::AnchorWrite,
) -> Option<String> {
    anchor
        .key
        .strip_prefix(crate::transcript_anchors::SUBAGENT_PREFIX)
        .and_then(canonical_uuid)
}

/// Durable outbox entry awaiting or recording Machine-side native cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConversationPurgeRecord {
    pub operation_id: String,
    pub machine_id: String,
    pub provider_id: String,
    pub account_id: String,
    pub source_session_id: String,
    pub native_conversation_id: String,
    pub state: String,
    pub attempts: i32,
    pub last_detail: Option<String>,
    pub next_attempt_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Authoritative reference check outcome for one scoped native conversation UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeConversationReferenceState {
    /// No surviving session (active, hibernated, or soft-deleted), subagent,
    /// legacy subagent event, staging/pending fork, active managed call, or
    /// unfinished uninstall operation pins this native conversation UUID.
    Unreferenced,
    /// A surviving session (including soft-deleted rows in retention), subagent,
    /// unbackfilled legacy subagent event, or staging/pending fork references it.
    RetainedByLiveSession,
    /// A session that still exists had it and was not cleared by its owner, or
    /// is in the Trash, from where it can be restored.
    KeptForSession,
    /// The ledger has, or may have, the binding of a session that could use it.
    /// What the main Store says about its conversations may be old.
    BindingMoved,
    /// The source session still participates in an unfinished managed call.
    ActiveManagedCall,
    /// An unfinished plugin uninstall operation still protects sessions on
    /// `(machine_id, provider_id)` for possible compensation.
    PinnedByUninstall,
}

/// Outcome of atomically claiming an outbox entry for Machine dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeConversationPurgeClaim {
    /// Claimed in `state = 'purging'` (or lease extended for an interrupted
    /// `'purging'` claim that must reconcile with the Machine).
    Claimed {
        record: NativeConversationPurgeRecord,
        /// Authoritative disposition from the locked claim transaction: `true`
        /// when extending an already-`'purging'` claim, `false` when transitioning
        /// freshly from `'pending'` or `'deferred'`.
        recovered: bool,
    },
    /// Reference check found an owner; entry moved to non-terminal `'deferred'`,
    /// or stays `'purging'` when an earlier attempt may have reached the Machine.
    Deferred {
        state: NativeConversationReferenceState,
        detail: String,
    },
    /// Already completed, claimed by another active lease, or missing.
    AlreadyClaimedOrSettled,
}

/// Snapshot of a session's native conversation scope captured before
/// `DELETE FROM sessions` cascades its child rows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgedSessionNativeScope {
    pub agent_no: i32,
    pub machine_id: String,
    pub provider_id: String,
    pub account_id: String,
    pub session_id: String,
    pub native_ids: BTreeSet<String>,
}

/// Canonical lowercase hyphenated UUID check for Antigravity native IDs.
#[must_use]
pub fn canonical_uuid(value: &str) -> Option<String> {
    let parsed = uuid::Uuid::parse_str(value).ok()?;
    let canonical = parsed.hyphenated().to_string();
    (canonical == value).then_some(canonical)
}

/// Deterministic idempotent operation ID for one `(machine, provider, account,
/// source_session, native_conversation)` purge tuple.
#[must_use]
pub fn purge_operation_id(
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    source_session_id: &str,
    native_conversation_id: &str,
) -> String {
    let scope = serde_json::to_vec(&(
        machine_id,
        provider_id,
        account_id,
        source_session_id,
        native_conversation_id,
    ))
    .expect("native purge scope serializes");
    let digest = sha2::Sha256::digest(scope);
    let mut id = String::from("native-purge-");
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// Deterministic 64-bit PostgreSQL transaction advisory lock key for one
/// canonical native conversation UUID, serializing transactional claims against
/// all reference writers (including unscoped staging fork records).
#[must_use]
pub(super) fn uuid_advisory_lock_key(native_conversation_id: &str) -> i64 {
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"cowboy-native-purge-uuid-v1:");
    hasher.update(native_conversation_id.as_bytes());
    let digest = hasher.finalize();
    i64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

pub(in crate::store) fn supports_native_conversation_purge(
    provider_id: &str,
    account_id: &str,
) -> bool {
    provider_id == "antigravity" && !account_id.is_empty() && account_id != "default"
}

pub(super) fn collect_candidate_uuids(
    agent_session_id: Option<String>,
    tracked_roots: Vec<String>,
    subagent_children: Vec<String>,
    transcript_children: Vec<String>,
) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    if let Some(root) = agent_session_id.and_then(|value| canonical_uuid(&value)) {
        ids.insert(root);
    }
    for root in tracked_roots {
        if let Some(uuid) = canonical_uuid(&root) {
            ids.insert(uuid);
        }
    }
    for child in subagent_children {
        if let Some(uuid) = canonical_uuid(&child) {
            ids.insert(uuid);
        }
    }
    for child in transcript_children {
        if let Some(uuid) = canonical_uuid(&child) {
            ids.insert(uuid);
        }
    }
    ids
}

pub(super) fn extract_fork_source_uuid(value: &serde_json::Value) -> Option<String> {
    value
        .get("source_agent_session_id")
        .and_then(serde_json::Value::as_str)
        .and_then(canonical_uuid)
}

pub(super) fn fork_setting_is_active(value: &serde_json::Value) -> bool {
    if !value.is_object() {
        return false;
    }
    !matches!(
        value.get("state").and_then(serde_json::Value::as_str),
        Some("forked" | "discarded" | "refused" | "failed" | "cancelled" | "abandoned")
    )
}

pub(super) fn fork_setting_references_native_id(
    value: &serde_json::Value,
    native_id: &str,
) -> bool {
    value
        .get("source_agent_session_id")
        .and_then(serde_json::Value::as_str)
        == Some(native_id)
        && fork_setting_is_active(value)
}

pub(super) fn fork_destination_id(key: &str) -> Option<&str> {
    key.strip_prefix(SESSION_FORK_PREFIX)
        .filter(|id| !id.is_empty())
}

pub(super) fn fork_source_session_id(value: &serde_json::Value) -> Option<&str> {
    value
        .get("source_session_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
}

/// Outbox rows of one kind, as a read-only view of the rule shows them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, sqlx::FromRow)]
pub struct NativeConversationPurgeCount {
    pub machine_id: String,
    pub provider_id: String,
    pub state: String,
    /// `kept` for a session that still exists, or `releasable`: the session is
    /// gone for good or was cleared. The claim still checks other references.
    pub class: String,
    pub conversations: i64,
}

pub(super) type PurgeTuple = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i32,
    Option<String>,
    i64,
    i64,
    i64,
);

pub(super) fn tuple_to_record(row: PurgeTuple) -> NativeConversationPurgeRecord {
    NativeConversationPurgeRecord {
        operation_id: row.0,
        machine_id: row.1,
        provider_id: row.2,
        account_id: row.3,
        source_session_id: row.4,
        native_conversation_id: row.5,
        state: row.6,
        attempts: row.7,
        last_detail: row.8,
        next_attempt_at_ms: row.9,
        created_at_ms: row.10,
        updated_at_ms: row.11,
    }
}

impl Store {
    /// Count the outbox by Machine, Provider, state and what the rule says now.
    pub async fn count_native_conversation_purges(
        &self,
    ) -> Result<Vec<NativeConversationPurgeCount>> {
        match &self.backend {
            StorageBackend::Postgres(pg) => queries::count_by_class_pg(&pg.pool).await,
            StorageBackend::Sqlite(db) => queries::count_by_class_sqlite(&db.pool).await,
        }
    }

    /// List pending, due deferred, or lease-expired `'purging'` outbox rows:
    /// first the longest due row of every account on every Machine, then the
    /// second of each. No state goes first. A claim that times out each time
    /// would otherwise fill every batch and keep all other rows from a turn.
    pub async fn list_due_native_conversation_purges(
        &self,
        now_ms: i64,
        limit: i64,
    ) -> Result<Vec<NativeConversationPurgeRecord>> {
        let rows: Vec<PurgeTuple> = match &self.backend {
            StorageBackend::Postgres(pg) => sql::query_as(
                "SELECT operation_id, machine_id, provider_id, account_id, source_session_id, \
                        native_conversation_id, state, attempts, last_detail, \
                        next_attempt_at_ms, created_at_ms, updated_at_ms \
                 FROM (SELECT *, ROW_NUMBER() OVER (\
                           PARTITION BY machine_id, provider_id, account_id \
                           ORDER BY next_attempt_at_ms, created_at_ms, operation_id) AS turn \
                       FROM native_conversation_purges \
                       WHERE state IN ('pending', 'deferred', 'purging') \
                         AND next_attempt_at_ms <= $1) AS due \
                 ORDER BY turn, next_attempt_at_ms, created_at_ms, operation_id \
                 LIMIT $2",
            )
            .bind(now_ms)
            .bind(limit)
            .fetch_all(&pg.pool)
            .await
            .context("list due PG native_conversation_purges")?,
            StorageBackend::Sqlite(db) => sql::query_as(
                "SELECT operation_id, machine_id, provider_id, account_id, source_session_id, \
                        native_conversation_id, state, attempts, last_detail, \
                        next_attempt_at_ms, created_at_ms, updated_at_ms \
                 FROM (SELECT *, ROW_NUMBER() OVER (\
                           PARTITION BY machine_id, provider_id, account_id \
                           ORDER BY next_attempt_at_ms, created_at_ms, operation_id) AS turn \
                       FROM native_conversation_purges \
                       WHERE state IN ('pending', 'deferred', 'purging') \
                         AND next_attempt_at_ms <= ?1) AS due \
                 ORDER BY turn, next_attempt_at_ms, created_at_ms, operation_id \
                 LIMIT ?2",
            )
            .bind(now_ms)
            .bind(limit)
            .fetch_all(&db.pool)
            .await
            .context("list due SQLite native_conversation_purges")?,
        };
        Ok(rows.into_iter().map(tuple_to_record).collect())
    }

    /// Check whether ANY surviving session (including soft-deleted sessions in
    /// retention), subagent observation, transcript anchor, unbackfilled legacy
    /// `cowboy_subagent` event, staging/pending fork, active managed call, or
    /// unfinished uninstall operation still pins `native_conversation_id`.
    pub async fn check_native_conversation_references(
        &self,
        machine_id: &str,
        provider_id: &str,
        account_id: &str,
        source_session_id: &str,
        native_conversation_id: &str,
    ) -> Result<NativeConversationReferenceState> {
        match &self.backend {
            StorageBackend::Postgres(pg) => {
                let mut tx = sql::begin(&pg.pool).await?;
                queries::check_references_pg_tx(
                    &mut tx,
                    machine_id,
                    provider_id,
                    account_id,
                    source_session_id,
                    native_conversation_id,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                let target = children::Target {
                    machine: machine_id.to_owned(),
                    provider: provider_id.to_owned(),
                    account: account_id.to_owned(),
                    conversation: native_conversation_id.to_owned(),
                };
                let moved = self.moved_references(&target, source_session_id).await?;
                let mut tx = sql::begin(&db.pool).await?;
                queries::check_references_sqlite_tx(&mut tx, &target, source_session_id, &moved)
                    .await
            }
        }
    }

    /// Atomically re-verify all durable references and claim `operation_id`
    /// into `state = 'purging'` (blocking concurrent reference writers until
    /// reconciled), or transition it to non-terminal `'deferred'` if pinned.
    pub async fn claim_native_conversation_purge(
        &self,
        operation_id: &str,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<NativeConversationPurgeClaim> {
        match &self.backend {
            StorageBackend::Postgres(pg) => {
                queries::claim_pg(pg, operation_id, now_ms, lease_ms).await
            }
            StorageBackend::Sqlite(db) => {
                queries::claim_with_ledger(self, db, operation_id, now_ms, lease_ms).await
            }
        }
    }

    /// Compare-and-set transition of a claimed `'purging'` entry to terminal
    /// `'completed'` after the Machine confirms `Purged` for `expected_attempts`.
    pub async fn settle_native_conversation_purge(
        &self,
        operation_id: &str,
        expected_attempts: i32,
        state: &str,
        detail: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        anyhow::ensure!(
            state == "completed",
            "only 'completed' is a terminal native_conversation_purges state, got {state:?}"
        );
        queries::settle_completed(self, operation_id, expected_attempts, detail, now_ms).await
    }

    /// Move a non-claimed (`pending`/`deferred`) entry to non-terminal
    /// `'deferred'` so it stays eligible for periodic re-check and explicit
    /// rearming when the pinning reference is released.
    pub async fn defer_native_conversation_purge(
        &self,
        operation_id: &str,
        next_attempt_at_ms: i64,
        detail: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        queries::defer_entry(self, operation_id, None, next_attempt_at_ms, detail, now_ms).await?;
        Ok(())
    }

    /// Compare-and-set release of a freshly claimed `'purging'` entry back to
    /// `'deferred'` ONLY when nothing was dispatched to the Machine and the
    /// claim attempt still matches `expected_attempts`.
    pub async fn release_undispatched_claim_to_deferred(
        &self,
        operation_id: &str,
        expected_attempts: i32,
        next_attempt_at_ms: i64,
        detail: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        queries::defer_entry(
            self,
            operation_id,
            Some(expected_attempts),
            next_attempt_at_ms,
            detail,
            now_ms,
        )
        .await
    }

    /// Compare-and-set release of a `'purging'` claim back to `'pending'` with
    /// backoff ONLY when the claim attempt still matches `expected_attempts`.
    pub async fn release_purge_claim_to_pending(
        &self,
        operation_id: &str,
        expected_attempts: i32,
        next_attempt_at_ms: i64,
        detail: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        queries::release_claim_to_pending(
            self,
            operation_id,
            expected_attempts,
            next_attempt_at_ms,
            detail,
            now_ms,
        )
        .await
    }

    /// Compare-and-set backoff update keeping a `'purging'` claim active while
    /// scheduling a retry for the matching `expected_attempts` claim.
    pub async fn keep_purge_claim_with_backoff(
        &self,
        operation_id: &str,
        expected_attempts: i32,
        next_attempt_at_ms: i64,
        detail: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        queries::keep_claim_with_backoff(
            self,
            operation_id,
            expected_attempts,
            next_attempt_at_ms,
            detail,
            now_ms,
        )
        .await
    }

    /// Keep a `pending` outbox row retryable with backoff on transient check error.
    pub async fn reschedule_native_conversation_purge(
        &self,
        operation_id: &str,
        next_attempt_at_ms: i64,
        detail: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        queries::reschedule_pending(self, operation_id, next_attempt_at_ms, detail, now_ms).await
    }

    /// Prune ONLY terminal `'completed'` outbox rows past retention; never
    /// prunes `'pending'`, `'purging'`, or `'deferred'` rows.
    pub async fn prune_settled_native_conversation_purges(
        &self,
        retention_days: i64,
    ) -> Result<u64> {
        let cutoff = Utc::now()
            .timestamp_millis()
            .saturating_sub(retention_days.saturating_mul(86_400_000));
        // R4-F5: Retain completed rows while `source_session_id` still exists
        // in `sessions` or `session_native_conversations`, so a later hard
        // delete cannot re-enqueue the same operation_id with attempts reset
        // to zero below a still-running Machine's attempt fence.
        let rows = match &self.backend {
            StorageBackend::Postgres(pg) => sql::query(
                "DELETE FROM native_conversation_purges p \
                 WHERE p.state = 'completed' AND p.updated_at_ms <= $1 \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM session_native_conversations snc \
                     WHERE snc.session_id = p.source_session_id \
                       AND snc.native_conversation_id = p.native_conversation_id \
                   ) \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM sessions s \
                     WHERE s.id = p.source_session_id \
                   )",
            )
            .bind(cutoff)
            .execute(&pg.pool)
            .await
            .context("prune PG completed native_conversation_purges")?
            .rows_affected(),
            StorageBackend::Sqlite(db) => sql::query(
                "DELETE FROM native_conversation_purges \
                 WHERE state = 'completed' AND updated_at_ms <= ?1 \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM session_native_conversations snc \
                     WHERE snc.session_id = native_conversation_purges.source_session_id \
                       AND snc.native_conversation_id = native_conversation_purges.native_conversation_id \
                   ) \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM sessions s \
                     WHERE s.id = native_conversation_purges.source_session_id \
                   )",
            )
            .bind(cutoff)
            .execute(&db.pool)
            .await
            .context("prune SQLite completed native_conversation_purges")?
            .rows_affected(),
        };
        Ok(rows)
    }
}
