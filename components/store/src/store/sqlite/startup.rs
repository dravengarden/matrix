//! Bounded SQLite startup reads. Keep the exact history counts off the
//! payload B-tree: events is a WITHOUT ROWID table whose primary key includes
//! the multi-gigabyte payload pages.

use super::*;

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
    provider_behavior: Option<serde_json::Value>,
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
    last_event_at_ms: Option<i64>,
    context_marker: Option<String>,
    turn_control_evidence: bool,
    awaiting_provider_recovery: bool,
}

impl SqliteSessionRow {
    fn into_meta(self, account_id: crate::provider_account::ProviderAccountId) -> SessionMeta {
        let last_usage =
            crate::store::session_metadata::decode_last_usage(self.last_usage, &self.id);
        SessionMeta {
            active_agent_no: u32::try_from(self.active_agent_no).unwrap_or(1),
            agent_count: u32::try_from(self.agent_count).unwrap_or(1).max(1),
            continued_from: None,
            handoff_resumed: false,
            forked_from: None,
            parent_session_id: None,
            sidebar_parent_id: None,
            trashed_with: None,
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
            provider_behavior: self
                .provider_behavior
                .and_then(|value| serde_json::from_value(value).ok()),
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
    pub(in crate::store) async fn load_restore_index(&self) -> Result<Vec<RestoreIndexRow>> {
        let session_rows: Vec<SqliteSessionRow> = sql::query_as(&format!(
            "SELECT id, CAST(COALESCE((SELECT agent_no FROM session_agents WHERE session_id=sessions.id AND state='active'),1) AS INTEGER) AS active_agent_no, (SELECT COUNT(*) FROM session_agents WHERE session_id=sessions.id) AS agent_count, created_at_ms, provider, provider_version, provider_generation_digest, \
             provider_account_id, provider_auth_generation, provider_behavior, machine_id, workspace_id, workspace_name, workspace_source_path, \
             execution_binding, cwd, title, origin, status, agent_session_id, \
             system, next_seq, queue, drafts, \
             config_options, config_preferences, mobile_review_state, folder_id, trashed_at_ms, last_usage, \
             COALESCE(owner_user_id, CASE WHEN required_policy_schema=1 THEN 'local' END) AS owner_user_id, \
             (SELECT username FROM users WHERE users.id = sessions.owner_user_id) AS owner_username, \
             (SELECT ts_ms FROM events INDEXED BY events_session_activity_idx \
              WHERE session_id = sessions.id AND {activity_predicate} \
              ORDER BY seq DESC LIMIT 1) AS last_event_at_ms, \
             (SELECT CASE WHEN json_extract(payload, '$.update.sessionUpdate') = '{switch_marker}' AND json_extract(payload, '$.update.resumesNative') = 1 THEN 'user_message_chunk' ELSE json_extract(payload, '$.update.sessionUpdate') END FROM events INDEXED BY events_session_context_marker_v2_idx \
              WHERE session_id = sessions.id AND json_extract(payload, '$.kind') = 'update' \
                 AND json_extract(payload, '$.update.sessionUpdate') IN ('user_message_chunk','cowboy_fork_origin',{boundaries}) \
              ORDER BY seq DESC LIMIT 1) AS context_marker, \
             EXISTS(SELECT 1 FROM events INDEXED BY events_session_turn_control_idx WHERE session_id = sessions.id AND ( \
               json_extract(payload, '$.kind') IS NULL \
               OR (json_extract(payload, '$.kind') = 'lifecycle' AND NOT COALESCE(json_extract(payload, '$.status') IN ('starting','running','exited','crashed'), FALSE)) \
               OR (json_extract(payload, '$.kind') = 'update' AND json_extract(payload, '$.update.sessionUpdate') IS NULL))) AS turn_control_evidence, \
             COALESCE((SELECT COALESCE(instr(json_extract(payload, '$.detail'), 'Provider authentication required - ') > 0, FALSE) \
              FROM events INDEXED BY events_session_auth_recovery_idx WHERE session_id = sessions.id AND (json_extract(payload, '$.kind') = 'turn_end' \
                OR (json_extract(payload, '$.kind') = 'lifecycle' AND json_extract(payload, '$.status') = 'crashed' AND json_extract(payload, '$.detail') IS NOT NULL)) \
              ORDER BY seq DESC LIMIT 1), FALSE) AS awaiting_provider_recovery \
             FROM sessions WHERE deleted_at_ms IS NULL \
             ORDER BY position IS NULL, position ASC, created_at_ms ASC",
            activity_predicate = activity_predicate(),
            boundaries = crate::context_rollover::boundary_updates_sql(),
            switch_marker = crate::context_rollover::AGENT_SWITCH_UPDATE,
        ))
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite sessions")?;

        // Startup is quiescent: collect exact counts once, then fetch the
        // independent bounded tails with limited concurrency. Ordered buffering
        // preserves the sidebar ordering and duplicate-queue-ID repair order.
        let counts: Vec<(String, i64, i64, i64)> = sql::query_as(RESTORE_EVENT_COUNTS)
            .fetch_all(&self.pool)
            .await
            .context("SELECT SQLite restore event counts")?;
        let counts: HashMap<_, _> = counts
            .into_iter()
            .map(|(id, count, first, last)| (id, (count, first, last)))
            .collect();
        Ok(session_rows
            .into_iter()
            .filter_map(|row| {
                let (count, first, last) =
                    counts
                        .get(&row.id)
                        .map_or((0, None, None), |(count, first, last)| {
                            (
                                u64::try_from(*count).unwrap_or(0),
                                u64::try_from(*first).ok(),
                                u64::try_from(*last).ok(),
                            )
                        });
                Self::restore_index_row(row, count, first, last)
            })
            .collect())
    }

    fn restore_index_row(
        row: SqliteSessionRow,
        event_count: u64,
        first_event_seq: Option<u64>,
        last_event_seq: Option<u64>,
    ) -> Option<RestoreIndexRow> {
        let id = row.id.clone();
        let Ok(account_id) = row.provider_account_id.clone().try_into() else {
            tracing::warn!(session_id = %id, "Skipping session with invalid Provider account identity");
            return None;
        };
        let last_event_at_ms = row.last_event_at_ms;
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
        Some(RestoreIndexRow {
            context_marker: row.context_marker.clone(),
            turn_control_evidence: row.turn_control_evidence,
            awaiting_provider_recovery: row.awaiting_provider_recovery,
            first_event_seq,
            last_event_seq,
            meta: row.into_meta(account_id),
            event_count,
            next_seq,
            queue,
            drafts,
            config_options,
            config_preferences,
            mobile_review_state,
            folder_id,
            last_event_at_ms,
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
