//! Bounded SQLite startup reads. Keep the exact history counts off the
//! payload B-tree: events is a WITHOUT ROWID table whose primary key includes
//! the multi-gigabyte payload pages.

use super::*;

mod index_reads;

#[derive(sqlx::FromRow)]
struct SqliteSessionRow {
    active_agent_no: i32,
    agent_count: i64,
    id: String,
    created_at_ms: i64,
    provider: String,
    provider_version: String,
    provider_generation_digest: String,
    provider_auth_generation: Option<i64>,
    provider_account_id: String,
    /// As it is stored: the text of one session must not fail the others.
    provider_behavior: Option<Vec<u8>>,
    machine_id: String,
    workspace_id: Option<String>,
    workspace_name: Option<String>,
    workspace_source_path: Option<String>,
    execution_binding: Option<serde_json::Value>,
    cwd: String,
    title: String,
    origin: String,
    status: String,
    agent_session_id: Option<String>,
    system: bool,
    next_seq: i64,
    queue: serde_json::Value,
    drafts: serde_json::Value,
    config_options: Option<serde_json::Value>,
    config_preferences: serde_json::Value,
    mobile_review_state: serde_json::Value,
    folder_id: Option<String>,
    trashed_at_ms: Option<i64>,
    last_usage: Option<serde_json::Value>,
    owner_user_id: Option<String>,
    owner_username: Option<String>,
}

impl SqliteSessionRow {
    fn into_meta(
        self,
        account_id: crate::provider_account::ProviderAccountId,
        provider_behavior: Option<serde_json::Value>,
    ) -> SessionMeta {
        let last_usage =
            crate::store::session_metadata::decode_last_usage(self.last_usage, &self.id);
        let provider_behavior =
            crate::store::session_metadata::decode_provider_behavior(provider_behavior, &self.id);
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
            paused: false,
            closing: false,
            // Restored last-reported usage (see the PostgreSQL row).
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
            prompts_held_mark: None,
            next_schedule_ms: None,
            owner_user_id: self.owner_user_id,
            owner_username: self.owner_username,
            trashed_at_ms: self.trashed_at_ms,
        }
    }
}

// The migration's partial index must match this predicate exactly. SQLite
// refuses INDEXED BY when it cannot prove the predicate implies the index.
fn activity_predicate() -> String {
    format!(
        "NOT (json_extract(payload, '$.kind') = 'lifecycle' OR \
         (json_extract(payload, '$.kind') = 'update' AND \
         json_extract(payload, '$.update.sessionUpdate') IN ({})))",
        crate::model::NON_ACTIVITY_SESSION_UPDATES_SQL,
    )
}

// The secondary index carries the full primary key (session_id, seq) in
// SQLite. Force the covering scan: without INDEXED BY the planner prefers
// the much larger table because its rows are already grouped by session.
const RESTORE_EVENT_COUNTS: &str = "SELECT session_id, count(*), min(seq), max(seq) FROM events INDEXED BY events_seq_idx GROUP BY session_id";

impl SqliteStorage {
    fn index_row(
        mut row: SqliteSessionRow,
        facts: index_reads::SessionFacts,
    ) -> Option<RestoreIndexRow> {
        let id = row.id.clone();
        let Ok(account_id) = row.provider_account_id.clone().try_into() else {
            tracing::warn!(session_id = %id, "Skipping session with invalid Provider account identity");
            return None;
        };
        let next_seq = u64::try_from(row.next_seq).unwrap_or(0);
        let queue = serde_json::from_value(row.queue.clone()).unwrap_or_default();
        let drafts = serde_json::from_value(row.drafts.clone()).unwrap_or_default();
        let config_options = row.config_options.clone();
        let config_preferences = if row.config_preferences.is_object() {
            row.config_preferences.clone()
        } else {
            serde_json::json!({})
        };
        let mobile_review_state = row.mobile_review_state.clone();
        let folder_id = row.folder_id.clone();
        let behavior = row.provider_behavior.take();
        let behavior = behavior.map(|text| crate::store::session_metadata::stored_behavior(&text));
        Some(RestoreIndexRow {
            context_marker: facts.context_marker,
            turn_control_evidence: facts.turn_control_evidence,
            awaiting_provider_recovery: facts.awaiting_provider_recovery,
            first_event_seq: facts.first_event_seq,
            last_event_seq: facts.last_event_seq,
            behavior_unreadable: crate::store::session_metadata::is_behavior_unreadable(
                behavior.as_ref(),
            ),
            meta: row.into_meta(account_id, behavior),
            event_count: facts.event_count,
            next_seq,
            queue,
            drafts,
            config_options,
            config_preferences,
            mobile_review_state,
            folder_id,
            last_event_at_ms: facts.last_event_at_ms,
            unavailable: None,
        })
    }

    /// The bounded transcript read is independent of the metadata row. The
    /// caller must supply a count from the same quiescent restore window.
    pub(in crate::store) async fn load_restore_tail(
        &self,
        id: &str,
        event_count: u64,
    ) -> Result<RestoreTail> {
        // octet_length(column) reads the record's byte length without loading
        // overflow payload pages. Only fetch payloads selected by the budget.
        let event_rows: Vec<EventRow> = sql::query_as(
            "WITH recent AS MATERIALIZED ( \
                 SELECT seq, octet_length(payload) AS bytes FROM events \
                 WHERE session_id = ?1 ORDER BY seq DESC LIMIT ?2 \
             ), sized AS ( \
                 SELECT seq, \
                        row_number() OVER (ORDER BY seq DESC) AS recent_rank, \
                        sum(bytes + ?4) \
                            OVER (ORDER BY seq DESC) AS cumulative_bytes \
                 FROM recent \
             ) \
             SELECT sized.seq, e.payload \
             FROM sized JOIN events e ON e.session_id = ?1 AND e.seq = sized.seq \
             WHERE sized.recent_rank = 1 OR sized.cumulative_bytes <= ?3 \
             ORDER BY sized.seq DESC",
        )
        .bind(id)
        .bind(i64::try_from(crate::model::HOT_TAIL).unwrap_or(i64::MAX))
        .bind(i64::try_from(crate::model::HOT_TAIL_MAX_BYTES).unwrap_or(i64::MAX))
        .bind(i64::try_from(id.len().saturating_add(64)).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite events for {id}"))?;
        let mut reached_start = event_count <= u64::try_from(event_rows.len()).unwrap_or(u64::MAX);
        let mut events: Vec<_> = event_rows
            .into_iter()
            .rev()
            .filter_map(|event| decode_event_row(event, id, "restore"))
            .collect();
        if crate::persistence::bound_restored_hot_log(&mut events) {
            reached_start = false;
        }
        Ok(RestoreTail {
            events,
            reached_start,
            history: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn restore_counts_use_covering_index() {
        let dir = tempfile::tempdir().unwrap();
        let storage = SqliteStorage::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        storage.migrate().await.unwrap();
        let plan: Vec<(i64, i64, i64, String)> =
            sql::query_as(&format!("EXPLAIN QUERY PLAN {RESTORE_EVENT_COUNTS}"))
                .fetch_all(&storage.pool)
                .await
                .unwrap();
        assert!(
            plan.iter()
                .any(|(_, _, _, detail)| detail.contains("COVERING INDEX events_seq_idx")),
            "{plan:?}"
        );
    }

    #[tokio::test]
    async fn restore_activity_uses_index_and_survives_canonical_rewrites() {
        let dir = tempfile::tempdir().unwrap();
        let storage = SqliteStorage::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        storage.migrate().await.unwrap();
        let meta = crate::store::fixtures::session("activity-test");
        storage.insert_session(&meta).await.unwrap();
        let id = &meta.id;
        let activity = serde_json::json!({"kind":"turn_end","stop_reason":"end_turn"});
        let lifecycle = serde_json::json!({"kind":"lifecycle","status":"exited"});
        let indexed = format!(
            "SELECT ts_ms FROM events INDEXED BY events_session_activity_idx \
             WHERE session_id = ?1 AND {} ORDER BY seq DESC LIMIT 1",
            activity_predicate()
        );
        let plan: Vec<(i64, i64, i64, String)> =
            sql::query_as(&format!("EXPLAIN QUERY PLAN {indexed}"))
                .bind(id)
                .fetch_all(&storage.pool)
                .await
                .unwrap();
        assert!(
            plan.iter()
                .any(|(_, _, _, detail)| detail.contains("events_session_activity_idx")),
            "{plan:?}"
        );
        for (seq, timestamp, payload) in [
            (1, 300, activity.clone()),
            (2, 100, activity),
            (3, 400, lifecycle.clone()),
        ] {
            sql::query(
                "INSERT INTO events(session_id, seq, ts_ms, payload) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(id)
            .bind(seq)
            .bind(timestamp)
            .bind(payload)
            .execute(&storage.pool)
            .await
            .unwrap();
        }
        // Every metadata update is excluded, even if it is newer than activity.
        for (offset, kind) in crate::model::NON_ACTIVITY_SESSION_UPDATES
            .iter()
            .enumerate()
        {
            sql::query(
                "INSERT INTO events(session_id, seq, ts_ms, payload) VALUES (?1, ?2, 500, ?3)",
            )
            .bind(id)
            .bind(i64::try_from(offset).unwrap() + 4)
            .bind(serde_json::json!({"kind":"update","update":{"sessionUpdate":kind}}))
            .execute(&storage.pool)
            .await
            .unwrap();
        }
        let loaded = storage.load_restore_index().await.unwrap();
        // Latest by sequence, not largest wall-clock timestamp.
        assert_eq!(loaded[0].last_event_at_ms, Some(100));
        sql::query("UPDATE events SET payload = ?2 WHERE session_id = ?1 AND seq = 2")
            .bind(id)
            .bind(lifecycle)
            .execute(&storage.pool)
            .await
            .unwrap();
        let loaded = storage.load_restore_index().await.unwrap();
        assert_eq!(loaded[0].last_event_at_ms, Some(300));
        sql::query("DELETE FROM events WHERE session_id = ?1")
            .bind(id)
            .execute(&storage.pool)
            .await
            .unwrap();
        let loaded = storage.load_restore_index().await.unwrap();
        assert_eq!(loaded[0].last_event_at_ms, None);
    }
}

#[cfg(test)]
#[tokio::test]
async fn restore_index_reads_agent_switched_through_the_v2_index() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .insert_session(&crate::store::fixtures::session("switched"))
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(
        &store,
        "switched",
        2,
        "claude-code",
        "default",
        Some("resumed"),
    )
    .await;
    let restored = store.load_restore_index().await.unwrap();
    assert_eq!(restored[0].meta.active_agent_no, 2);
    assert!(restored[0].context_has_user_message());
}
