//! Atomic per-session in-flight prompt tracking and salvage transactions (R5-H1, R5-H2).
//!
//! Stores each session's in-flight prompts and bounded salvage receipt
//! deduplication log under `settings[session_in_flight_prompts:<session_id>]`,
//! and commits queue ownership transfers (`Upsert`) and salvage requeues
//! (`Salvage`) in the same SQL transaction as `sessions.queue` / `sessions.drafts`.

use crate::store::observed_sql as sql;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store, strip_nul};
use crate::model::QueuedMessage;

pub const MAX_PERSISTED_IN_FLIGHT_PER_SESSION: usize = 32;
pub const MAX_SEEN_SALVAGE_RECEIPTS_PER_SESSION: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedInFlightRow {
    pub command_id: String,
    pub prompt: serde_json::Value,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedInFlightState {
    #[serde(default)]
    pub prompts: Vec<PersistedInFlightRow>,
    #[serde(default)]
    pub seen_receipts: Vec<String>,
}

/// Atomic mutation on `settings[session_in_flight_prompts:<session_id>]`
/// committed in the same SQL transaction as `sessions.queue` / `sessions.drafts`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum InFlightPromptOp {
    /// Commit a per-command recovery record before handing off `CoreCommand::Prompt`,
    /// optionally updating `sessions.queue` / `sessions.drafts` in the same transaction (R5-H2).
    Upsert {
        command_id: String,
        prompt: serde_json::Value,
        update_pending_queue: bool,
    },
    /// Atomically deduplicate `receipt_key`, retire `command_id` (if tracked),
    /// and update `sessions.queue` / `sessions.drafts` with the salvaged prompt (R5-H1).
    /// Returns `Ok(false)` without touching `sessions` when `receipt_key` was already
    /// committed or when `require_tracked` is true and `command_id` is absent.
    Salvage {
        command_id: String,
        receipt_key: String,
        require_tracked: bool,
    },
}

/// Standalone FIFO retirement on `settings[session_in_flight_prompts:<session_id>]`
/// that preserves `seen_receipts` and all unrelated in-flight commands.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum InFlightPromptMutation {
    RetireCommand { command_id: String },
    RetireCmid { cmid: String },
    RetireTurn { turn_id: String },
}

pub fn persisted_in_flight_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        crate::model::settings_keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX
    )
}

/// Parse persisted state backwards-compatibly from either the legacy JSON array
/// (`Vec<PersistedInFlightRow>`) or the structured object (`PersistedInFlightState`).
pub fn parse_persisted_in_flight_state(
    value: Option<&serde_json::Value>,
) -> PersistedInFlightState {
    let Some(value) = value else {
        return PersistedInFlightState::default();
    };
    if value.is_null() {
        return PersistedInFlightState::default();
    }
    if value.is_array() {
        let prompts = serde_json::from_value(value.clone()).unwrap_or_default();
        return PersistedInFlightState {
            prompts,
            seen_receipts: Vec::new(),
        };
    }
    serde_json::from_value(value.clone()).unwrap_or_default()
}

pub fn encode_persisted_in_flight_state(state: &PersistedInFlightState) -> serde_json::Value {
    if state.prompts.is_empty() && state.seen_receipts.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(state).unwrap_or(serde_json::Value::Null)
    }
}

/// Apply `op` to `state`. Returns `true` when the transaction should commit
/// (and update `sessions` when applicable), or `false` when deduplicated / rejected.
pub fn apply_op_to_state(state: &mut PersistedInFlightState, op: &InFlightPromptOp) -> bool {
    match op {
        InFlightPromptOp::Upsert {
            command_id, prompt, ..
        } => {
            state
                .prompts
                .retain(|entry| entry.command_id != *command_id);
            while state.prompts.len() >= MAX_PERSISTED_IN_FLIGHT_PER_SESSION {
                state.prompts.remove(0);
            }
            state.prompts.push(PersistedInFlightRow {
                command_id: command_id.clone(),
                prompt: prompt.clone(),
            });
            true
        }
        InFlightPromptOp::Salvage {
            command_id,
            receipt_key,
            require_tracked,
        } => {
            if state.seen_receipts.iter().any(|k| k == receipt_key) {
                return false;
            }
            let pos = state
                .prompts
                .iter()
                .position(|entry| entry.command_id == *command_id);
            if *require_tracked && pos.is_none() {
                return false;
            }
            if let Some(idx) = pos {
                state.prompts.remove(idx);
            }
            while state.seen_receipts.len() >= MAX_SEEN_SALVAGE_RECEIPTS_PER_SESSION {
                state.seen_receipts.remove(0);
            }
            state.seen_receipts.push(receipt_key.clone());
            true
        }
    }
}

/// Apply a retirement mutation without disturbing `seen_receipts`. Returns `true` if modified.
pub fn apply_mutation_to_state(
    state: &mut PersistedInFlightState,
    mutation: &InFlightPromptMutation,
) -> bool {
    let before = state.prompts.len();
    match mutation {
        InFlightPromptMutation::RetireCommand { command_id } => {
            state
                .prompts
                .retain(|entry| entry.command_id != *command_id);
        }
        InFlightPromptMutation::RetireCmid { cmid } => {
            state.prompts.retain(|entry| {
                entry.prompt.get("cmid").and_then(serde_json::Value::as_str) != Some(cmid.as_str())
            });
        }
        InFlightPromptMutation::RetireTurn { turn_id } => {
            state.prompts.retain(|entry| {
                entry
                    .prompt
                    .get("turn_id")
                    .and_then(serde_json::Value::as_str)
                    != Some(turn_id.as_str())
            });
        }
    }
    state.prompts.len() != before
}

impl Store {
    pub async fn update_pending_with_in_flight_op(
        &self,
        session_id: &str,
        queue: &[QueuedMessage],
        drafts: &[QueuedMessage],
        op: &InFlightPromptOp,
    ) -> Result<bool> {
        let now = chrono::Utc::now().timestamp_millis();
        match &self.backend {
            StorageBackend::Postgres(pg) => {
                pg.update_pending_with_in_flight_op(session_id, queue, drafts, op, now)
                    .await
            }
            StorageBackend::Sqlite(sq) => {
                sq.update_pending_with_in_flight_op(session_id, queue, drafts, op, now)
                    .await
            }
        }
    }

    pub async fn mutate_in_flight_prompts(
        &self,
        session_id: &str,
        mutation: &InFlightPromptMutation,
    ) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        match &self.backend {
            StorageBackend::Postgres(pg) => {
                pg.mutate_in_flight_prompts(session_id, mutation, now).await
            }
            StorageBackend::Sqlite(sq) => {
                sq.mutate_in_flight_prompts(session_id, mutation, now).await
            }
        }
    }

    pub async fn load_in_flight_prompt_state(
        &self,
        session_id: &str,
    ) -> Result<PersistedInFlightState> {
        match &self.backend {
            StorageBackend::Postgres(pg) => pg.load_in_flight_prompt_state(session_id).await,
            StorageBackend::Sqlite(sq) => sq.load_in_flight_prompt_state(session_id).await,
        }
    }

    pub async fn in_flight_prompt_receipt_seen(
        &self,
        session_id: &str,
        receipt_key: &str,
    ) -> Result<bool> {
        let state = self.load_in_flight_prompt_state(session_id).await?;
        Ok(state.seen_receipts.iter().any(|k| k == receipt_key))
    }
}

macro_rules! in_flight_impl {
    (
        $backend:ty,
        $begin_sql:literal,
        $select_sql:literal,
        $upsert_setting_sql:literal,
        $bind_now_for_setting:expr,
        $update_session_sql:literal,
        $bind_now_for_session:expr
    ) => {
        impl $backend {
            async fn load_in_flight_prompt_state(
                &self,
                session_id: &str,
            ) -> Result<PersistedInFlightState> {
                let key = persisted_in_flight_key(session_id);
                let row: Option<(serde_json::Value,)> =
                    sql::query_as("SELECT value FROM settings WHERE key = $1")
                        .bind(&key)
                        .fetch_optional(&self.pool)
                        .await
                        .with_context(|| format!("SELECT in-flight prompt state {key}"))?;
                Ok(parse_persisted_in_flight_state(row.as_ref().map(|(v,)| v)))
            }

            async fn update_pending_with_in_flight_op(
                &self,
                session_id: &str,
                queue: &[QueuedMessage],
                drafts: &[QueuedMessage],
                op: &InFlightPromptOp,
                now_ms: i64,
            ) -> Result<bool> {
                let key = persisted_in_flight_key(session_id);
                let mut tx = sql::labeled_begin(
                    &self.pool,
                    $begin_sql,
                    "in_flight_prompts::update_pending_with_in_flight_op",
                )
                .await?;
                let existing: Option<(serde_json::Value,)> = sql::query_as($select_sql)
                    .bind(&key)
                    .fetch_optional(&mut *tx)
                    .await
                    .with_context(|| format!("SELECT in-flight prompt state {key}"))?;
                let mut state = parse_persisted_in_flight_state(existing.as_ref().map(|(v,)| v));
                if !apply_op_to_state(&mut state, op) {
                    sql::commit(tx).await?;
                    return Ok(false);
                }
                let mut encoded = encode_persisted_in_flight_state(&state);
                strip_nul(&mut encoded);
                let setting_query = sql::query($upsert_setting_sql).bind(&key).bind(&encoded);
                let setting_query = if $bind_now_for_setting {
                    setting_query.bind(now_ms)
                } else {
                    setting_query
                };
                setting_query
                    .execute(&mut *tx)
                    .await
                    .with_context(|| format!("UPSERT in-flight prompt state {key}"))?;

                let should_update_pending = match op {
                    InFlightPromptOp::Upsert {
                        update_pending_queue,
                        ..
                    } => *update_pending_queue,
                    InFlightPromptOp::Salvage { .. } => true,
                };
                if should_update_pending {
                    let mut queue_json = serde_json::to_value(queue).context("serialize queue")?;
                    let mut drafts_json =
                        serde_json::to_value(drafts).context("serialize drafts")?;
                    strip_nul(&mut queue_json);
                    strip_nul(&mut drafts_json);
                    let session_query = sql::query($update_session_sql)
                        .bind(&queue_json)
                        .bind(&drafts_json);
                    let session_query = if $bind_now_for_session {
                        session_query.bind(now_ms).bind(session_id)
                    } else {
                        session_query.bind(session_id)
                    };
                    session_query
                        .execute(&mut *tx)
                        .await
                        .with_context(|| format!("UPDATE session pending {session_id}"))?;
                }
                sql::commit(tx).await?;
                Ok(true)
            }

            async fn mutate_in_flight_prompts(
                &self,
                session_id: &str,
                mutation: &InFlightPromptMutation,
                now_ms: i64,
            ) -> Result<()> {
                let key = persisted_in_flight_key(session_id);
                let mut tx = sql::labeled_begin(
                    &self.pool,
                    $begin_sql,
                    "in_flight_prompts::mutate_in_flight_prompts",
                )
                .await?;
                let existing: Option<(serde_json::Value,)> = sql::query_as($select_sql)
                    .bind(&key)
                    .fetch_optional(&mut *tx)
                    .await
                    .with_context(|| format!("SELECT in-flight prompt state {key}"))?;
                let mut state = parse_persisted_in_flight_state(existing.as_ref().map(|(v,)| v));
                if !apply_mutation_to_state(&mut state, mutation) {
                    sql::commit(tx).await?;
                    return Ok(());
                }
                let mut encoded = encode_persisted_in_flight_state(&state);
                strip_nul(&mut encoded);
                let setting_query = sql::query($upsert_setting_sql).bind(&key).bind(&encoded);
                let setting_query = if $bind_now_for_setting {
                    setting_query.bind(now_ms)
                } else {
                    setting_query
                };
                setting_query
                    .execute(&mut *tx)
                    .await
                    .with_context(|| format!("UPSERT in-flight prompt state {key}"))?;
                sql::commit(tx).await?;
                Ok(())
            }
        }
    };
}

in_flight_impl!(
    PostgresStorage,
    "BEGIN",
    "SELECT value FROM settings WHERE key = $1 FOR UPDATE",
    "INSERT INTO settings(key, value, updated_at) VALUES ($1, $2, now()) \
     ON CONFLICT (key) DO UPDATE SET value = $2, updated_at = now()",
    false,
    "UPDATE sessions SET queue = $1, drafts = $2, updated_at = now() WHERE id = $3",
    false
);

in_flight_impl!(
    SqliteStorage,
    "BEGIN IMMEDIATE",
    "SELECT value FROM settings WHERE key = ?1",
    "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3) \
     ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms",
    true,
    "UPDATE sessions SET queue = ?1, drafts = ?2, updated_at_ms = ?3 WHERE id = ?4",
    true
);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn conformance(url: &str) {
        let root = std::env::temp_dir().join(format!("cowboy-in-flight-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Store::connect(url, root.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let sid = format!("in-flight-sess-{}", uuid::Uuid::new_v4());
        let meta = serde_json::from_value(json!({
            "id": sid,
            "provider": "antigravity",
            "machine_id": "hawk",
            "cwd": "/workspace",
            "title": "in-flight-test",
            "origin": "web",
            "status": "running"
        }))
        .unwrap();
        store.insert_session(&meta).await.unwrap();
        let q1 = QueuedMessage {
            id: "q1".into(),
            text: "first prompt".into(),
            content: vec![json!({"type": "text", "text": "first prompt"})],
            cmid: None,
            schedule: None,
            origin: None,
            initiator: None,
            explicit: None,
        };
        store
            .update_pending(&sid, std::slice::from_ref(&q1), &[])
            .await
            .unwrap();

        // R5-H2: Atomic handoff transfers q1 out of sessions.queue AND inserts cmd-1 in one TX.
        let op_upsert = InFlightPromptOp::Upsert {
            command_id: "cmd-1".into(),
            prompt: json!({"session_id": sid, "turn_id": "t-1", "cmid": null, "content": [{"type": "text", "text": "first prompt"}]}),
            update_pending_queue: true,
        };
        assert!(
            store
                .update_pending_with_in_flight_op(&sid, &[], &[], &op_upsert)
                .await
                .unwrap()
        );
        let state = store.load_in_flight_prompt_state(&sid).await.unwrap();
        assert_eq!(state.prompts.len(), 1);
        assert_eq!(state.prompts[0].command_id, "cmd-1");
        let restored = store.load_all().await.unwrap();
        let row = restored.iter().find(|r| r.meta.id == sid).unwrap();
        assert!(row.queue.is_empty());

        // Add a second prompt cmd-2 so we can verify retirement preserves seen_receipts.
        let op_upsert_2 = InFlightPromptOp::Upsert {
            command_id: "cmd-2".into(),
            prompt: json!({"session_id": sid, "turn_id": "t-2", "cmid": "c-2", "content": [{"type": "text", "text": "second"}]}),
            update_pending_queue: false,
        };
        assert!(
            store
                .update_pending_with_in_flight_op(&sid, &[], &[], &op_upsert_2)
                .await
                .unwrap()
        );

        // R5-H1: Atomic salvage commits receipt dedup + cmd-1 retirement + queue reinsertion in one TX.
        verify_salvage_and_retire(&store, &sid, &q1).await;

        let _ = std::fs::remove_dir_all(&root);
    }

    async fn verify_salvage_and_retire(store: &Store, sid: &str, q1: &QueuedMessage) {
        let op_salvage = InFlightPromptOp::Salvage {
            command_id: "cmd-1".into(),
            receipt_key: "worker:epoch-1:42".into(),
            require_tracked: true,
        };
        assert!(
            store
                .update_pending_with_in_flight_op(sid, std::slice::from_ref(q1), &[], &op_salvage)
                .await
                .unwrap()
        );
        assert!(
            store
                .in_flight_prompt_receipt_seen(sid, "worker:epoch-1:42")
                .await
                .unwrap()
        );
        let state = store.load_in_flight_prompt_state(sid).await.unwrap();
        assert_eq!(state.prompts.len(), 1);
        assert_eq!(state.prompts[0].command_id, "cmd-2");
        let restored = store.load_all().await.unwrap();
        let row = restored.iter().find(|r| r.meta.id == sid).unwrap();
        assert_eq!(row.queue.len(), 1);
        assert_eq!(row.queue[0].text, "first prompt");

        // Replaying the same receipt_key must return Ok(false) and leave sessions.queue untouched.
        let dup = QueuedMessage {
            id: "q-dup".into(),
            text: "duplicate".into(),
            ..q1.clone()
        };
        assert!(
            !store
                .update_pending_with_in_flight_op(sid, &[q1.clone(), dup], &[], &op_salvage)
                .await
                .unwrap()
        );
        let restored = store.load_all().await.unwrap();
        let row = restored.iter().find(|r| r.meta.id == sid).unwrap();
        assert_eq!(row.queue.len(), 1);

        // Retiring cmd-2 via mutate_in_flight_prompts preserves seen_receipts.
        store
            .mutate_in_flight_prompts(
                sid,
                &InFlightPromptMutation::RetireCommand {
                    command_id: "cmd-2".into(),
                },
            )
            .await
            .unwrap();
        let state = store.load_in_flight_prompt_state(sid).await.unwrap();
        assert!(state.prompts.is_empty());
        assert_eq!(state.seen_receipts, vec!["worker:epoch-1:42".to_owned()]);
    }

    #[tokio::test]
    async fn sqlite_in_flight_prompts_atomic_contract() {
        conformance("sqlite::memory:").await;
    }
}
