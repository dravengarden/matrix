//! Durable completed-turn cursor index, Linked Fork reservation receipts,
//! and atomic handoff-cancellation commits.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use super::to_i64_seq;
use crate::store::{PostgresStorage, SqliteStorage, StorageBackend, Store};

/// Exact `(message_id, before_seq)` pair persisted at `TurnEnd` so cold-history
/// forks and `latest_completed` resolve an exact cutoff even after hot-tail
/// trimming or Controller restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCompletion {
    pub session_id: String,
    pub context_generation: u64,
    pub message_id: String,
    pub before_seq: u64,
    pub completed_at_ms: i64,
}

/// Durable reservation & idempotency receipt for one Linked Fork (`duplicate`).
/// Lifecycle: `"reserved"` -> `"ready"` -> `"deleted"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateReceipt {
    pub owner_user_id: String,
    pub source_session_id: String,
    pub operation_id: String,
    pub fingerprint: String,
    pub destination_session_id: String,
    pub before_seq: u64,
    pub workspace_base: Option<String>,
    pub workspace_include_uncommitted: Option<bool>,
    pub state: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Atomic reservation outcome for a Linked Fork operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReserveOutcome {
    Reserved,
    Existing(DuplicateReceipt),
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

impl Store {
    /// Persist one completed-turn `(message_id -> before_seq)` cursor.
    pub async fn upsert_turn_completion(&self, completion: &TurnCompletion) -> Result<()> {
        dispatch!(self, upsert_turn_completion(completion))
    }

    /// Return the newest `(message_id, before_seq)` recorded for `session_id`
    /// in `context_generation`.
    pub async fn latest_turn_completion(
        &self,
        session_id: &str,
        context_generation: u64,
    ) -> Result<Option<(String, u64)>> {
        dispatch!(self, latest_turn_completion(session_id, context_generation))
    }

    /// Resolve `before_seq` for an exact `(session_id, context_generation, message_id)`.
    pub async fn turn_completion_before_seq(
        &self,
        session_id: &str,
        context_generation: u64,
        message_id: &str,
    ) -> Result<Option<u64>> {
        dispatch!(
            self,
            turn_completion_before_seq(session_id, context_generation, message_id)
        )
    }

    /// Cold-history fallback for historical native forks matching hot-path
    /// turn-final and current-generation semantics in one snapshot transaction.
    pub async fn find_message_turn_before_seq(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<u64>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return dispatch!(self, find_message_turn_before_seq(session_id, message_id));
        };
        // Before the rows: a turn that ends or begins in between is seen there.
        let status: Option<String> = sql::query_scalar(
            "SELECT status FROM sessions WHERE id = ?1 AND deleted_at_ms IS NULL",
        )
        .bind(session_id)
        .fetch_optional(&db.pool)
        .await
        .with_context(|| format!("read SQLite session state for cold fork {session_id}"))?;
        let Some(status) = status else {
            return Ok(None);
        };
        match self.ledger_transcript(session_id).await? {
            Some(mut rows) => rows.turn_after_message(message_id, status == "busy").await,
            None => {
                db.find_message_turn_before_seq(session_id, message_id)
                    .await
            }
        }
    }

    /// Look up a durable Linked Fork receipt by `(owner, source, operation)`.
    pub async fn duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
    ) -> Result<Option<DuplicateReceipt>> {
        dispatch!(
            self,
            duplicate_receipt(owner_user_id, source_session_id, operation_id)
        )
    }

    /// Atomically reserve `(owner, source, operation)` BEFORE creating the
    /// destination session. Returns `Existing(receipt)` on conflict.
    pub async fn reserve_duplicate_receipt(
        &self,
        receipt: &DuplicateReceipt,
    ) -> Result<ReserveOutcome> {
        dispatch!(self, reserve_duplicate_receipt(receipt))
    }

    /// Transition a reserved receipt to `"ready"` ONLY while it is still
    /// `"reserved"` and its destination session row is durably present.
    pub async fn complete_duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
        updated_at_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            complete_duplicate_receipt(
                owner_user_id,
                source_session_id,
                operation_id,
                updated_at_ms
            )
        )
    }

    /// Mark a receipt `"deleted"` so retries fail explicitly instead of
    /// silently creating a fresh copy after deletion.
    pub async fn mark_duplicate_receipt_deleted(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
        updated_at_ms: i64,
    ) -> Result<()> {
        dispatch!(
            self,
            mark_duplicate_receipt_deleted(
                owner_user_id,
                source_session_id,
                operation_id,
                updated_at_ms,
            )
        )
    }

    /// Remove an uncommitted reservation after creation failed before the
    /// destination existed.
    pub async fn delete_duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
    ) -> Result<()> {
        dispatch!(
            self,
            delete_duplicate_receipt(owner_user_id, source_session_id, operation_id)
        )
    }

    /// Atomically update `from`'s and `to`'s persisted `queue` and `drafts` in a
    /// single database transaction so a crash can never strand or lose pending
    /// drafts, schedules, attachments, or queued prompts across Replace or
    /// idempotent cancel replay.
    pub async fn transfer_session_pending_atomic(
        &self,
        from_session_id: &str,
        from_queue: &[crate::model::QueuedMessage],
        from_drafts: &[crate::model::QueuedMessage],
        to_session_id: &str,
        to_queue: &[crate::model::QueuedMessage],
        to_drafts: &[crate::model::QueuedMessage],
    ) -> Result<()> {
        dispatch!(
            self,
            transfer_session_pending_atomic(
                from_session_id,
                from_queue,
                from_drafts,
                to_session_id,
                to_queue,
                to_drafts,
            )
        )
    }

    /// Atomically CAS-clear the cancelled handoff destination's persisted queue
    /// (requiring exact match with `expected_queue`), record the cancelled
    /// destination receipt setting (requiring it is not already cancelled), and
    /// delete its lineage edge in one database transaction. Returns `Ok(false)`
    /// if the durable queue or receipt changed concurrently.
    pub async fn commit_handoff_cancellation(
        &self,
        destination_session_id: &str,
        expected_queue: &[crate::model::QueuedMessage],
        setting_key: &str,
        setting_value: &serde_json::Value,
    ) -> Result<bool> {
        let cancelled = dispatch!(
            self,
            commit_handoff_cancellation(
                destination_session_id,
                expected_queue,
                setting_key,
                setting_value,
            )
        )?;
        self.release_fork_rows(Some(destination_session_id)).await;
        Ok(cancelled)
    }

    /// Atomically CAS-cancel a handoff destination AND restore its carried
    /// drafts and carried queued rows back onto `source_session_id` in one
    /// database transaction. Returns `Ok(false)` if destination's durable
    /// queue/drafts or receipt changed concurrently, or if `source_session_id`
    /// no longer exists.
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_handoff_cancellation_with_restore(
        &self,
        destination_session_id: &str,
        expected_dest_queue: &[crate::model::QueuedMessage],
        expected_dest_drafts: &[crate::model::QueuedMessage],
        dest_next_drafts: &[crate::model::QueuedMessage],
        source_session_id: &str,
        source_next_queue: &[crate::model::QueuedMessage],
        source_next_drafts: &[crate::model::QueuedMessage],
        setting_key: &str,
        setting_value: &serde_json::Value,
    ) -> Result<bool> {
        let cancelled = dispatch!(
            self,
            commit_handoff_cancellation_with_restore(
                destination_session_id,
                expected_dest_queue,
                expected_dest_drafts,
                dest_next_drafts,
                source_session_id,
                source_next_queue,
                source_next_drafts,
                setting_key,
                setting_value,
            )
        )?;
        self.release_fork_rows(Some(destination_session_id)).await;
        Ok(cancelled)
    }

    /// Highest `seq` of a `context_cleared` event persisted for `session_id`.
    /// Used by reserved fork recovery to detect whether a Clear wiped an
    /// un-edged prefix after crash/restart.
    pub async fn latest_context_clear_seq(&self, session_id: &str) -> Result<Option<u64>> {
        if let Some(mut rows) = self.ledger_transcript(session_id).await? {
            return rows.latest_clear().await;
        }
        dispatch!(self, latest_context_clear_seq(session_id))
    }

    /// Return `(source_session_id, before_seq)` pairs for all `"reserved"`
    /// duplicate receipts with `before_seq > 0` so startup restores freeze
    /// floors before any new events arrive.
    pub async fn load_reserved_duplicate_freeze_floors(&self) -> Result<Vec<(String, u64)>> {
        dispatch!(self, load_reserved_duplicate_freeze_floors())
    }
}

fn sanitized_json<T: serde::Serialize + ?Sized>(
    value: &T,
    label: &str,
) -> Result<serde_json::Value> {
    let mut json = serde_json::to_value(value).with_context(|| format!("serialize {label}"))?;
    crate::store::strip_nul(&mut json);
    Ok(json)
}

fn sanitized_json_string<T: serde::Serialize + ?Sized>(value: &T, label: &str) -> Result<String> {
    let json = sanitized_json(value, label)?;
    serde_json::to_string(&json).with_context(|| format!("encode {label}"))
}

type PgReceiptRow = (
    String,
    String,
    i64,
    Option<String>,
    Option<bool>,
    String,
    i64,
    i64,
);

type SqliteReceiptRow = (
    String,
    String,
    i64,
    Option<String>,
    Option<i64>,
    String,
    i64,
    i64,
);

impl PostgresStorage {
    pub(super) async fn upsert_turn_completion(&self, c: &TurnCompletion) -> Result<()> {
        sql::query(
            "INSERT INTO session_turn_completions              (session_id, context_generation, message_id, before_seq, created_at_ms)              VALUES ($1, $2, $3, $4, $5)              ON CONFLICT (session_id, context_generation, message_id) DO UPDATE SET                before_seq = GREATEST(session_turn_completions.before_seq, EXCLUDED.before_seq),                created_at_ms = EXCLUDED.created_at_ms",
        )
        .bind(&c.session_id)
        .bind(to_i64_seq(c.context_generation)?)
        .bind(&c.message_id)
        .bind(to_i64_seq(c.before_seq)?)
        .bind(c.completed_at_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPSERT turn completion for {}", c.session_id))?;
        Ok(())
    }

    pub(super) async fn latest_turn_completion(
        &self,
        session_id: &str,
        context_generation: u64,
    ) -> Result<Option<(String, u64)>> {
        let row: Option<(String, i64)> = sql::query_as(
            "SELECT message_id, before_seq FROM session_turn_completions              WHERE session_id = $1 AND context_generation = $2              ORDER BY before_seq DESC LIMIT 1",
        )
        .bind(session_id)
        .bind(to_i64_seq(context_generation)?)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT latest turn completion for {session_id}"))?;
        Ok(row.map(|(msg, seq)| (msg, u64::try_from(seq).unwrap_or(0))))
    }

    pub(super) async fn turn_completion_before_seq(
        &self,
        session_id: &str,
        context_generation: u64,
        message_id: &str,
    ) -> Result<Option<u64>> {
        let seq: Option<i64> = sql::query_scalar(
            "SELECT before_seq FROM session_turn_completions              WHERE session_id = $1 AND context_generation = $2 AND message_id = $3",
        )
        .bind(session_id)
        .bind(to_i64_seq(context_generation)?)
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT turn completion cursor for {session_id}"))?;
        Ok(seq.and_then(|value| u64::try_from(value).ok()))
    }

    pub(super) async fn find_message_turn_before_seq(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<u64>> {
        let mut tx = sql::begin(&self.pool).await?;
        sql::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        let sess: Option<(String, i64)> = sql::query_as(
            "SELECT status, next_seq FROM sessions WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("read PG session state for cold fork {session_id}"))?;
        let Some((status, next_seq)) = sess else {
            return Ok(None);
        };
        let boundary_floor: Option<i64> = sql::query_scalar(&format!(
            "SELECT MAX(seq) FROM events WHERE session_id = $1                AND payload->>'kind' = 'update'                AND payload->'update'->>'sessionUpdate' IN ({})",
            crate::context_rollover::boundary_updates_sql(),
        ))
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await
        .with_context(|| format!("scan PG context boundary for {session_id}"))?;
        let msg_seq: Option<i64> = sql::query_scalar(
            "SELECT MAX(seq) FROM events              WHERE session_id = $1                AND ($3::bigint IS NULL OR seq > $3)                AND payload->>'kind' = 'update'                AND payload->'update'->>'sessionUpdate' = 'agent_message_chunk'                AND payload->'update'->>'messageId' = $2",
        )
        .bind(session_id)
        .bind(message_id)
        .bind(boundary_floor)
        .fetch_one(&mut *tx)
        .await
        .with_context(|| format!("scan PG message seq for {session_id}/{message_id}"))?;
        let Some(msg_seq) = msg_seq else {
            return Ok(None);
        };
        let boundary: Option<(i64, String)> = sql::query_as(
            "SELECT seq, payload->>'kind' FROM events              WHERE session_id = $1 AND seq > $2                AND (                  payload->>'kind' = 'turn_end'                  OR (payload->>'kind' = 'update'                      AND payload->'update'->>'sessionUpdate' = 'user_message_chunk'                      AND COALESCE(payload->'update'->'_meta'->>'cowboyDelivery', '') <> 'current_turn')                )              ORDER BY seq ASC LIMIT 1",
        )
        .bind(session_id)
        .bind(msg_seq)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("scan PG turn boundary after {session_id}:{msg_seq}"))?;
        let upper = boundary.as_ref().map(|(seq, _)| *seq);
        let has_later_answer: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM events              WHERE session_id = $1 AND seq > $2 AND ($3::bigint IS NULL OR seq < $3)                AND payload->>'kind' = 'update'                AND payload->'update'->>'sessionUpdate' = 'agent_message_chunk'                AND payload->'update'->>'messageId' IS NOT NULL                AND payload->'update'->>'messageId' <> $4)",
        )
        .bind(session_id)
        .bind(msg_seq)
        .bind(upper)
        .bind(message_id)
        .fetch_one(&mut *tx)
        .await
        .with_context(|| format!("verify PG turn-final message for {session_id}/{message_id}"))?;
        sql::commit(tx).await?;
        if has_later_answer {
            return Ok(None);
        }
        match boundary {
            Some((seq, kind)) => {
                let seq_u64 = u64::try_from(seq).ok();
                Ok(seq_u64.map(|s| {
                    if kind == "turn_end" {
                        s.saturating_add(1)
                    } else {
                        s
                    }
                }))
            }
            None if status == "busy" => Ok(None),
            None => Ok(u64::try_from(next_seq).ok()),
        }
    }

    pub(super) async fn duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
    ) -> Result<Option<DuplicateReceipt>> {
        let row: Option<PgReceiptRow> = sql::query_as(
            "SELECT fingerprint, destination_session_id, before_seq, workspace_base,                     workspace_include_uncommitted, state, created_at_ms, updated_at_ms              FROM session_duplicate_receipts              WHERE owner_user_id = $1 AND source_session_id = $2 AND operation_id = $3",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT duplicate receipt")?;
        Ok(row.map(
            |(
                fingerprint,
                destination_session_id,
                before_seq,
                workspace_base,
                workspace_include_uncommitted,
                state,
                created_at_ms,
                updated_at_ms,
            )| DuplicateReceipt {
                owner_user_id: owner_user_id.to_owned(),
                source_session_id: source_session_id.to_owned(),
                operation_id: operation_id.to_owned(),
                fingerprint,
                destination_session_id,
                before_seq: u64::try_from(before_seq).unwrap_or(0),
                workspace_base,
                workspace_include_uncommitted,
                state,
                created_at_ms,
                updated_at_ms,
            },
        ))
    }

    pub(super) async fn reserve_duplicate_receipt(
        &self,
        receipt: &DuplicateReceipt,
    ) -> Result<ReserveOutcome> {
        let done = sql::query(
            "INSERT INTO session_duplicate_receipts              (owner_user_id, source_session_id, operation_id, fingerprint,               destination_session_id, before_seq, workspace_base, workspace_include_uncommitted,               state, created_at_ms, updated_at_ms)              VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)              ON CONFLICT (owner_user_id, source_session_id, operation_id) DO NOTHING",
        )
        .bind(&receipt.owner_user_id)
        .bind(&receipt.source_session_id)
        .bind(&receipt.operation_id)
        .bind(&receipt.fingerprint)
        .bind(&receipt.destination_session_id)
        .bind(to_i64_seq(receipt.before_seq)?)
        .bind(receipt.workspace_base.as_deref())
        .bind(receipt.workspace_include_uncommitted)
        .bind(&receipt.state)
        .bind(receipt.created_at_ms)
        .bind(receipt.updated_at_ms)
        .execute(&self.pool)
        .await
        .context("INSERT duplicate receipt reservation")?;
        if done.rows_affected() > 0 {
            return Ok(ReserveOutcome::Reserved);
        }
        let existing = self
            .duplicate_receipt(
                &receipt.owner_user_id,
                &receipt.source_session_id,
                &receipt.operation_id,
            )
            .await?
            .context("duplicate receipt vanished immediately after conflict")?;
        Ok(ReserveOutcome::Existing(existing))
    }

    pub(super) async fn complete_duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
        updated_at_ms: i64,
    ) -> Result<bool> {
        let done = sql::query(
            "UPDATE session_duplicate_receipts SET state = 'ready', updated_at_ms = $4              WHERE owner_user_id = $1 AND source_session_id = $2 AND operation_id = $3                AND state = 'reserved'                AND EXISTS (SELECT 1 FROM sessions WHERE id = destination_session_id AND deleted_at IS NULL)",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .bind(updated_at_ms)
        .execute(&self.pool)
        .await
        .context("UPDATE duplicate receipt ready")?;
        Ok(done.rows_affected() == 1)
    }

    pub(super) async fn mark_duplicate_receipt_deleted(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
        updated_at_ms: i64,
    ) -> Result<()> {
        sql::query(
            "UPDATE session_duplicate_receipts SET state = 'deleted', updated_at_ms = $4              WHERE owner_user_id = $1 AND source_session_id = $2 AND operation_id = $3",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .bind(updated_at_ms)
        .execute(&self.pool)
        .await
        .context("UPDATE duplicate receipt deleted")?;
        Ok(())
    }

    pub(super) async fn delete_duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
    ) -> Result<()> {
        sql::query(
            "DELETE FROM session_duplicate_receipts              WHERE owner_user_id = $1 AND source_session_id = $2 AND operation_id = $3                AND state = 'reserved'",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .execute(&self.pool)
        .await
        .context("DELETE duplicate receipt reservation")?;
        Ok(())
    }

    pub(super) async fn transfer_session_pending_atomic(
        &self,
        from_session_id: &str,
        from_queue: &[crate::model::QueuedMessage],
        from_drafts: &[crate::model::QueuedMessage],
        to_session_id: &str,
        to_queue: &[crate::model::QueuedMessage],
        to_drafts: &[crate::model::QueuedMessage],
    ) -> Result<()> {
        let from_q = sanitized_json(from_queue, "PG from queue")?;
        let from_d = sanitized_json(from_drafts, "PG from drafts")?;
        let to_q = sanitized_json(to_queue, "PG to queue")?;
        let to_d = sanitized_json(to_drafts, "PG to drafts")?;
        let mut tx = sql::begin(&self.pool).await?;
        let dst_updated = sql::query(
            "UPDATE sessions SET queue = $2::jsonb, drafts = $3::jsonb, updated_at = now()              WHERE id = $1",
        )
        .bind(to_session_id)
        .bind(&to_q)
        .bind(&to_d)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("update PG destination pending {to_session_id}"))?;
        if dst_updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            anyhow::bail!("destination session {to_session_id} missing during pending transfer");
        }
        let src_updated = sql::query(
            "UPDATE sessions SET queue = $2::jsonb, drafts = $3::jsonb, updated_at = now()              WHERE id = $1",
        )
        .bind(from_session_id)
        .bind(&from_q)
        .bind(&from_d)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("update PG source pending {from_session_id}"))?;
        if src_updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            anyhow::bail!("source session {from_session_id} missing during pending transfer");
        }
        sql::commit(tx).await?;
        Ok(())
    }

    pub(super) async fn commit_handoff_cancellation(
        &self,
        destination_session_id: &str,
        expected_queue: &[crate::model::QueuedMessage],
        setting_key: &str,
        setting_value: &serde_json::Value,
    ) -> Result<bool> {
        let expected_queue_json = sanitized_json(expected_queue, "PG expected queue")?;
        let setting_val = sanitized_json(setting_value, "PG cancelled handoff receipt")?;
        let mut tx = sql::begin(&self.pool).await?;
        let updated = sql::query(
            "UPDATE sessions SET queue = '[]'::jsonb, updated_at = now()              WHERE id = $1 AND queue = $2::jsonb",
        )
        .bind(destination_session_id)
        .bind(&expected_queue_json)
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!("CAS clear PG queue for cancelled handoff {destination_session_id}")
        })?;
        if updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        let existing_state: Option<Option<String>> = sql::query_scalar(
            "SELECT value->'delivery'->>'state' FROM settings WHERE key = $1 FOR UPDATE",
        )
        .bind(setting_key)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("check PG handoff receipt {setting_key}"))?;
        if existing_state.flatten().as_deref() == Some("cancelled") {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        sql::query(
            "INSERT INTO settings (key, value, updated_at) VALUES ($1, $2, now())              ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
        )
        .bind(setting_key)
        .bind(&setting_val)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("save PG cancelled handoff receipt {setting_key}"))?;
        sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = $1")
            .bind(destination_session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("delete PG cancelled handoff lineage {destination_session_id}")
            })?;
        let continued_key = format!(
            "{}{destination_session_id}",
            crate::model::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        sql::query("DELETE FROM settings WHERE key = $1")
            .bind(&continued_key)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("delete PG cancelled continuation mark {continued_key}"))?;
        sql::commit(tx).await?;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn commit_handoff_cancellation_with_restore(
        &self,
        destination_session_id: &str,
        expected_dest_queue: &[crate::model::QueuedMessage],
        expected_dest_drafts: &[crate::model::QueuedMessage],
        dest_next_drafts: &[crate::model::QueuedMessage],
        source_session_id: &str,
        source_next_queue: &[crate::model::QueuedMessage],
        source_next_drafts: &[crate::model::QueuedMessage],
        setting_key: &str,
        setting_value: &serde_json::Value,
    ) -> Result<bool> {
        let expected_q = sanitized_json(expected_dest_queue, "PG expected queue")?;
        let expected_d = sanitized_json(expected_dest_drafts, "PG expected drafts")?;
        let dest_d = sanitized_json(dest_next_drafts, "PG destination drafts")?;
        let src_q = sanitized_json(source_next_queue, "PG source queue")?;
        let src_d = sanitized_json(source_next_drafts, "PG source drafts")?;
        let setting_val = sanitized_json(setting_value, "PG cancelled handoff receipt")?;
        let mut tx = sql::begin(&self.pool).await?;
        let updated = sql::query(
            "UPDATE sessions SET queue = '[]'::jsonb, drafts = $4::jsonb, updated_at = now()              WHERE id = $1 AND queue = $2::jsonb AND drafts = $3::jsonb",
        )
        .bind(destination_session_id)
        .bind(&expected_q)
        .bind(&expected_d)
        .bind(&dest_d)
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!("CAS clear PG queue/drafts for cancelled handoff {destination_session_id}")
        })?;
        if updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        let existing_state: Option<Option<String>> = sql::query_scalar(
            "SELECT value->'delivery'->>'state' FROM settings WHERE key = $1 FOR UPDATE",
        )
        .bind(setting_key)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("check PG handoff receipt {setting_key}"))?;
        if existing_state.flatten().as_deref() == Some("cancelled") {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        let restored = sql::query(
            "UPDATE sessions SET queue = $2::jsonb, drafts = $3::jsonb, updated_at = now()              WHERE id = $1",
        )
        .bind(source_session_id)
        .bind(&src_q)
        .bind(&src_d)
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!("restore PG source queue/drafts for cancelled handoff {source_session_id}")
        })?;
        if restored.rows_affected() != 1 {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        sql::query(
            "INSERT INTO settings (key, value, updated_at) VALUES ($1, $2, now())              ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
        )
        .bind(setting_key)
        .bind(&setting_val)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("save PG cancelled handoff receipt {setting_key}"))?;
        sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = $1")
            .bind(destination_session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("delete PG cancelled handoff lineage {destination_session_id}")
            })?;
        let continued_key = format!(
            "{}{destination_session_id}",
            crate::model::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        sql::query("DELETE FROM settings WHERE key = $1")
            .bind(&continued_key)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("delete PG cancelled continuation mark {continued_key}"))?;
        sql::commit(tx).await?;
        Ok(true)
    }

    pub(super) async fn latest_context_clear_seq(&self, session_id: &str) -> Result<Option<u64>> {
        let seq: Option<i64> = sql::query_scalar(
            "SELECT MAX(seq) FROM events WHERE session_id = $1                AND payload->>'kind' = 'update'                AND payload->'update'->>'sessionUpdate' = $2",
        )
        .bind(session_id)
        .bind(crate::context_rollover::CLEAR_UPDATE)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("read PG latest context_cleared seq for {session_id}"))?;
        Ok(seq.and_then(|v| u64::try_from(v).ok()))
    }

    pub(super) async fn load_reserved_duplicate_freeze_floors(&self) -> Result<Vec<(String, u64)>> {
        let rows: Vec<(String, i64)> = sql::query_as(
            "SELECT source_session_id, before_seq FROM session_duplicate_receipts              WHERE state = 'reserved' AND before_seq > 0",
        )
        .fetch_all(&self.pool)
        .await
        .context("SELECT PG reserved duplicate freeze floors")?;
        Ok(rows
            .into_iter()
            .filter_map(|(sid, seq)| u64::try_from(seq).ok().map(|s| (sid, s)))
            .collect())
    }
}

impl SqliteStorage {
    pub(super) async fn upsert_turn_completion(&self, c: &TurnCompletion) -> Result<()> {
        sql::query(
            "INSERT INTO session_turn_completions              (session_id, context_generation, message_id, before_seq, created_at_ms)              VALUES (?1, ?2, ?3, ?4, ?5)              ON CONFLICT (session_id, context_generation, message_id) DO UPDATE SET                before_seq = max(session_turn_completions.before_seq, excluded.before_seq),                created_at_ms = excluded.created_at_ms",
        )
        .bind(&c.session_id)
        .bind(to_i64_seq(c.context_generation)?)
        .bind(&c.message_id)
        .bind(to_i64_seq(c.before_seq)?)
        .bind(c.completed_at_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPSERT SQLite turn completion for {}", c.session_id))?;
        Ok(())
    }

    pub(super) async fn latest_turn_completion(
        &self,
        session_id: &str,
        context_generation: u64,
    ) -> Result<Option<(String, u64)>> {
        let row: Option<(String, i64)> = sql::query_as(
            "SELECT message_id, before_seq FROM session_turn_completions              WHERE session_id = ?1 AND context_generation = ?2              ORDER BY before_seq DESC LIMIT 1",
        )
        .bind(session_id)
        .bind(to_i64_seq(context_generation)?)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite latest turn completion for {session_id}"))?;
        Ok(row.map(|(msg, seq)| (msg, u64::try_from(seq).unwrap_or(0))))
    }

    pub(super) async fn turn_completion_before_seq(
        &self,
        session_id: &str,
        context_generation: u64,
        message_id: &str,
    ) -> Result<Option<u64>> {
        let seq: Option<i64> = sql::query_scalar(
            "SELECT before_seq FROM session_turn_completions              WHERE session_id = ?1 AND context_generation = ?2 AND message_id = ?3",
        )
        .bind(session_id)
        .bind(to_i64_seq(context_generation)?)
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite turn completion cursor for {session_id}"))?;
        Ok(seq.and_then(|value| u64::try_from(value).ok()))
    }

    pub(super) async fn find_message_turn_before_seq(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<u64>> {
        let mut tx = sql::begin(&self.pool).await?;
        let sess: Option<(String, i64)> = sql::query_as(
            "SELECT status, next_seq FROM sessions WHERE id = ?1 AND deleted_at_ms IS NULL",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("read SQLite session state for cold fork {session_id}"))?;
        let Some((status, next_seq)) = sess else {
            return Ok(None);
        };
        let boundary_floor: Option<i64> = sql::query_scalar(&format!(
            "SELECT MAX(seq) FROM events WHERE session_id = ?1                AND json_extract(payload, '$.kind') = 'update'                AND json_extract(payload, '$.update.sessionUpdate') IN ({})",
            crate::context_rollover::boundary_updates_sql(),
        ))
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await
        .with_context(|| format!("scan SQLite context boundary for {session_id}"))?;
        let msg_seq: Option<i64> = sql::query_scalar(
            "SELECT MAX(seq) FROM events              WHERE session_id = ?1                AND (?3 IS NULL OR seq > ?3)                AND json_extract(payload, '$.kind') = 'update'                AND json_extract(payload, '$.update.sessionUpdate') = 'agent_message_chunk'                AND json_extract(payload, '$.update.messageId') = ?2",
        )
        .bind(session_id)
        .bind(message_id)
        .bind(boundary_floor)
        .fetch_one(&mut *tx)
        .await
        .with_context(|| format!("scan SQLite message seq for {session_id}/{message_id}"))?;
        let Some(msg_seq) = msg_seq else {
            return Ok(None);
        };
        let boundary: Option<(i64, String)> = sql::query_as(
            "SELECT seq, json_extract(payload, '$.kind') FROM events              WHERE session_id = ?1 AND seq > ?2                AND (                  json_extract(payload, '$.kind') = 'turn_end'                  OR (json_extract(payload, '$.kind') = 'update'                      AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk'                      AND COALESCE(json_extract(payload, '$.update._meta.cowboyDelivery'), '') <> 'current_turn')                )              ORDER BY seq ASC LIMIT 1",
        )
        .bind(session_id)
        .bind(msg_seq)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("scan SQLite turn boundary after {session_id}:{msg_seq}"))?;
        let upper = boundary.as_ref().map(|(seq, _)| *seq);
        let has_later_answer: i64 = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM events              WHERE session_id = ?1 AND seq > ?2 AND (?3 IS NULL OR seq < ?3)                AND json_extract(payload, '$.kind') = 'update'                AND json_extract(payload, '$.update.sessionUpdate') = 'agent_message_chunk'                AND json_extract(payload, '$.update.messageId') IS NOT NULL                AND json_extract(payload, '$.update.messageId') <> ?4)",
        )
        .bind(session_id)
        .bind(msg_seq)
        .bind(upper)
        .bind(message_id)
        .fetch_one(&mut *tx)
        .await
        .with_context(|| format!("verify SQLite turn-final message for {session_id}/{message_id}"))?;
        sql::commit(tx).await?;
        if has_later_answer != 0 {
            return Ok(None);
        }
        match boundary {
            Some((seq, kind)) => {
                let seq_u64 = u64::try_from(seq).ok();
                Ok(seq_u64.map(|s| {
                    if kind == "turn_end" {
                        s.saturating_add(1)
                    } else {
                        s
                    }
                }))
            }
            None if status == "busy" => Ok(None),
            None => Ok(u64::try_from(next_seq).ok()),
        }
    }

    pub(super) async fn duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
    ) -> Result<Option<DuplicateReceipt>> {
        let row: Option<SqliteReceiptRow> = sql::query_as(
            "SELECT fingerprint, destination_session_id, before_seq, workspace_base,                     workspace_include_uncommitted, state, created_at_ms, updated_at_ms              FROM session_duplicate_receipts              WHERE owner_user_id = ?1 AND source_session_id = ?2 AND operation_id = ?3",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite duplicate receipt")?;
        Ok(row.map(
            |(
                fingerprint,
                destination_session_id,
                before_seq,
                workspace_base,
                workspace_include_uncommitted,
                state,
                created_at_ms,
                updated_at_ms,
            )| DuplicateReceipt {
                owner_user_id: owner_user_id.to_owned(),
                source_session_id: source_session_id.to_owned(),
                operation_id: operation_id.to_owned(),
                fingerprint,
                destination_session_id,
                before_seq: u64::try_from(before_seq).unwrap_or(0),
                workspace_base,
                workspace_include_uncommitted: workspace_include_uncommitted.map(|v| v != 0),
                state,
                created_at_ms,
                updated_at_ms,
            },
        ))
    }

    pub(super) async fn reserve_duplicate_receipt(
        &self,
        receipt: &DuplicateReceipt,
    ) -> Result<ReserveOutcome> {
        let done = sql::query(
            "INSERT INTO session_duplicate_receipts              (owner_user_id, source_session_id, operation_id, fingerprint,               destination_session_id, before_seq, workspace_base, workspace_include_uncommitted,               state, created_at_ms, updated_at_ms)              VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)              ON CONFLICT (owner_user_id, source_session_id, operation_id) DO NOTHING",
        )
        .bind(&receipt.owner_user_id)
        .bind(&receipt.source_session_id)
        .bind(&receipt.operation_id)
        .bind(&receipt.fingerprint)
        .bind(&receipt.destination_session_id)
        .bind(to_i64_seq(receipt.before_seq)?)
        .bind(receipt.workspace_base.as_deref())
        .bind(receipt.workspace_include_uncommitted.map(i64::from))
        .bind(&receipt.state)
        .bind(receipt.created_at_ms)
        .bind(receipt.updated_at_ms)
        .execute(&self.pool)
        .await
        .context("INSERT SQLite duplicate receipt reservation")?;
        if done.rows_affected() > 0 {
            return Ok(ReserveOutcome::Reserved);
        }
        let existing = self
            .duplicate_receipt(
                &receipt.owner_user_id,
                &receipt.source_session_id,
                &receipt.operation_id,
            )
            .await?
            .context("SQLite duplicate receipt vanished immediately after conflict")?;
        Ok(ReserveOutcome::Existing(existing))
    }

    pub(super) async fn complete_duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
        updated_at_ms: i64,
    ) -> Result<bool> {
        let done = sql::query(
            "UPDATE session_duplicate_receipts SET state = 'ready', updated_at_ms = ?4              WHERE owner_user_id = ?1 AND source_session_id = ?2 AND operation_id = ?3                AND state = 'reserved'                AND EXISTS (SELECT 1 FROM sessions WHERE id = destination_session_id AND deleted_at_ms IS NULL)",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .bind(updated_at_ms)
        .execute(&self.pool)
        .await
        .context("UPDATE SQLite duplicate receipt ready")?;
        Ok(done.rows_affected() == 1)
    }

    pub(super) async fn mark_duplicate_receipt_deleted(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
        updated_at_ms: i64,
    ) -> Result<()> {
        sql::query(
            "UPDATE session_duplicate_receipts SET state = 'deleted', updated_at_ms = ?4              WHERE owner_user_id = ?1 AND source_session_id = ?2 AND operation_id = ?3",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .bind(updated_at_ms)
        .execute(&self.pool)
        .await
        .context("UPDATE SQLite duplicate receipt deleted")?;
        Ok(())
    }

    pub(super) async fn delete_duplicate_receipt(
        &self,
        owner_user_id: &str,
        source_session_id: &str,
        operation_id: &str,
    ) -> Result<()> {
        sql::query(
            "DELETE FROM session_duplicate_receipts              WHERE owner_user_id = ?1 AND source_session_id = ?2 AND operation_id = ?3                AND state = 'reserved'",
        )
        .bind(owner_user_id)
        .bind(source_session_id)
        .bind(operation_id)
        .execute(&self.pool)
        .await
        .context("DELETE SQLite duplicate receipt reservation")?;
        Ok(())
    }

    pub(super) async fn transfer_session_pending_atomic(
        &self,
        from_session_id: &str,
        from_queue: &[crate::model::QueuedMessage],
        from_drafts: &[crate::model::QueuedMessage],
        to_session_id: &str,
        to_queue: &[crate::model::QueuedMessage],
        to_drafts: &[crate::model::QueuedMessage],
    ) -> Result<()> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let from_q = sanitized_json_string(from_queue, "SQLite from queue")?;
        let from_d = sanitized_json_string(from_drafts, "SQLite from drafts")?;
        let to_q = sanitized_json_string(to_queue, "SQLite to queue")?;
        let to_d = sanitized_json_string(to_drafts, "SQLite to drafts")?;
        let mut tx = sql::immediate(
            &self.pool,
            "session_lineage::transfer_session_pending_atomic",
        )
        .await?;
        let dst_updated = sql::query(
            "UPDATE sessions SET queue = ?2, drafts = ?3, updated_at_ms = ?4 WHERE id = ?1",
        )
        .bind(to_session_id)
        .bind(&to_q)
        .bind(&to_d)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("update SQLite destination pending {to_session_id}"))?;
        if dst_updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            anyhow::bail!("destination session {to_session_id} missing during pending transfer");
        }
        let src_updated = sql::query(
            "UPDATE sessions SET queue = ?2, drafts = ?3, updated_at_ms = ?4 WHERE id = ?1",
        )
        .bind(from_session_id)
        .bind(&from_q)
        .bind(&from_d)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("update SQLite source pending {from_session_id}"))?;
        if src_updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            anyhow::bail!("source session {from_session_id} missing during pending transfer");
        }
        sql::commit(tx).await?;
        Ok(())
    }

    pub(super) async fn commit_handoff_cancellation(
        &self,
        destination_session_id: &str,
        expected_queue: &[crate::model::QueuedMessage],
        setting_key: &str,
        setting_value: &serde_json::Value,
    ) -> Result<bool> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let expected_queue_json =
            serde_json::to_string(expected_queue).context("serialize SQLite expected queue")?;
        let value_json =
            serde_json::to_string(setting_value).context("serialize cancelled setting")?;
        let mut tx =
            sql::immediate(&self.pool, "session_lineage::commit_handoff_cancellation").await?;
        let updated = sql::query(
            "UPDATE sessions SET queue = '[]', updated_at_ms = ?2 WHERE id = ?1 AND queue = ?3",
        )
        .bind(destination_session_id)
        .bind(now_ms)
        .bind(&expected_queue_json)
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!("CAS clear SQLite queue for cancelled handoff {destination_session_id}")
        })?;
        if updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        let existing_state: Option<Option<String>> = sql::query_scalar(
            "SELECT json_extract(value, '$.delivery.state') FROM settings WHERE key = ?1",
        )
        .bind(setting_key)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("check SQLite handoff receipt {setting_key}"))?;
        if existing_state.flatten().as_deref() == Some("cancelled") {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        sql::query(
            "INSERT INTO settings (key, value, updated_at_ms) VALUES (?1, ?2, ?3)              ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(setting_key)
        .bind(&value_json)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("save SQLite cancelled handoff receipt {setting_key}"))?;
        sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = ?1")
            .bind(destination_session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("delete SQLite cancelled handoff lineage {destination_session_id}")
            })?;
        let continued_key = format!(
            "{}{destination_session_id}",
            crate::model::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        sql::query("DELETE FROM settings WHERE key = ?1")
            .bind(&continued_key)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("delete SQLite cancelled continuation mark {continued_key}")
            })?;
        sql::commit(tx).await?;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn commit_handoff_cancellation_with_restore(
        &self,
        destination_session_id: &str,
        expected_dest_queue: &[crate::model::QueuedMessage],
        expected_dest_drafts: &[crate::model::QueuedMessage],
        dest_next_drafts: &[crate::model::QueuedMessage],
        source_session_id: &str,
        source_next_queue: &[crate::model::QueuedMessage],
        source_next_drafts: &[crate::model::QueuedMessage],
        setting_key: &str,
        setting_value: &serde_json::Value,
    ) -> Result<bool> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let expected_q = sanitized_json_string(expected_dest_queue, "SQLite expected queue")?;
        let expected_d = sanitized_json_string(expected_dest_drafts, "SQLite expected drafts")?;
        let dest_d = sanitized_json_string(dest_next_drafts, "SQLite dest drafts")?;
        let src_q = sanitized_json_string(source_next_queue, "SQLite source queue")?;
        let src_d = sanitized_json_string(source_next_drafts, "SQLite source drafts")?;
        let value_json = sanitized_json_string(setting_value, "SQLite cancelled setting")?;
        let mut tx = sql::immediate(
            &self.pool,
            "session_lineage::commit_handoff_cancellation_with_restore",
        )
        .await?;
        let updated = sql::query(
            "UPDATE sessions SET queue = '[]', drafts = ?5, updated_at_ms = ?2              WHERE id = ?1 AND queue = ?3 AND drafts = ?4",
        )
        .bind(destination_session_id)
        .bind(now_ms)
        .bind(&expected_q)
        .bind(&expected_d)
        .bind(&dest_d)
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!("CAS clear SQLite queue/drafts for cancelled handoff {destination_session_id}")
        })?;
        if updated.rows_affected() != 1 {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        let existing_state: Option<Option<String>> = sql::query_scalar(
            "SELECT json_extract(value, '$.delivery.state') FROM settings WHERE key = ?1",
        )
        .bind(setting_key)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("check SQLite handoff receipt {setting_key}"))?;
        if existing_state.flatten().as_deref() == Some("cancelled") {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        let restored = sql::query(
            "UPDATE sessions SET queue = ?2, drafts = ?3, updated_at_ms = ?4 WHERE id = ?1",
        )
        .bind(source_session_id)
        .bind(&src_q)
        .bind(&src_d)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!("restore SQLite source queue/drafts for cancelled handoff {source_session_id}")
        })?;
        if restored.rows_affected() != 1 {
            sql::rollback(tx).await?;
            return Ok(false);
        }
        sql::query(
            "INSERT INTO settings (key, value, updated_at_ms) VALUES (?1, ?2, ?3)              ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(setting_key)
        .bind(&value_json)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("save SQLite cancelled handoff receipt {setting_key}"))?;
        sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = ?1")
            .bind(destination_session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("delete SQLite cancelled handoff lineage {destination_session_id}")
            })?;
        let continued_key = format!(
            "{}{destination_session_id}",
            crate::model::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        sql::query("DELETE FROM settings WHERE key = ?1")
            .bind(&continued_key)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("delete SQLite cancelled continuation mark {continued_key}")
            })?;
        sql::commit(tx).await?;
        Ok(true)
    }

    pub(super) async fn latest_context_clear_seq(&self, session_id: &str) -> Result<Option<u64>> {
        let seq: Option<i64> = sql::query_scalar(
            "SELECT MAX(seq) FROM events WHERE session_id = ?1                AND json_extract(payload, '$.kind') = 'update'                AND json_extract(payload, '$.update.sessionUpdate') = ?2",
        )
        .bind(session_id)
        .bind(crate::context_rollover::CLEAR_UPDATE)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("read SQLite latest context_cleared seq for {session_id}"))?;
        Ok(seq.and_then(|v| u64::try_from(v).ok()))
    }

    pub(super) async fn load_reserved_duplicate_freeze_floors(&self) -> Result<Vec<(String, u64)>> {
        let rows: Vec<(String, i64)> = sql::query_as(
            "SELECT source_session_id, before_seq FROM session_duplicate_receipts              WHERE state = 'reserved' AND before_seq > 0",
        )
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite reserved duplicate freeze floors")?;
        Ok(rows
            .into_iter()
            .filter_map(|(sid, seq)| u64::try_from(seq).ok().map(|s| (sid, s)))
            .collect())
    }
}
