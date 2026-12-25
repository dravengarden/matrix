use super::*;
use crate::core::Event;

fn update(seq: u64, value: serde_json::Value) -> Envelope {
    Envelope {
        session_id: "sess-test".to_owned(),
        seq,
        event: Event::Update { update: value },
        cmid: None,
    }
}

#[test]
fn reducer_coalesces_text_at_the_first_seq() {
    let mut reducer = EventReducer::default();
    let first = reducer
        .reduce(update(
            10,
            serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "m1",
                "content": {"type": "text", "text": "hello "}
            }),
        ))
        .expect("first chunk persists");
    assert_eq!(first.seq, 10);
    let joined = reducer
        .reduce(update(
            11,
            serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "m1",
                "content": {"type": "text", "text": "world"}
            }),
        ))
        .expect("second chunk updates canonical row");
    assert_eq!(joined.seq, 10);
    let Event::Update { update } = joined.event else {
        panic!("update")
    };
    assert_eq!(update["content"]["text"], "hello world");
}

#[test]
fn reducer_folds_tool_updates_into_the_original_call() {
    let mut reducer = EventReducer::default();
    reducer.reduce(update(
        20,
        serde_json::json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tool-1",
            "title": "run",
            "status": "pending"
        }),
    ));
    let folded = reducer
        .reduce(update(
            21,
            serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tool-1",
                "status": "completed",
                "content": [{"type": "text", "text": "ok"}]
            }),
        ))
        .expect("tool update folds");
    assert_eq!(folded.seq, 20);
    let Event::Update { update } = folded.event else {
        panic!("update")
    };
    assert_eq!(update["sessionUpdate"], "tool_call");
    assert_eq!(update["status"], "completed");
    assert_eq!(update["title"], "run");
}

#[test]
fn reducer_drops_transient_frames() {
    let mut reducer = EventReducer::default();
    assert!(
        reducer
            .reduce(update(
                30,
                serde_json::json!({"sessionUpdate": "usage_update", "used": 1, "size": 2}),
            ))
            .is_none()
    );
}

#[tokio::test]
async fn store_writer_coalesces_metadata_and_preserves_clear_ordering() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("writer-batch.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite");
    store.migrate().await.expect("migrate");

    let mut meta = cowboy::core::SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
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
        id: "sess-batch".to_owned(),
        created_at_ms: None,
        provider: "antigravity".to_owned(),
        provider_version: "0.2.45".to_owned(),
        provider_generation_digest: "sha256:test".to_owned(),
        provider_auth_generation: Some(1),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".to_owned(),
        title: "batch".to_owned(),
        status: Status::Starting,
        origin: cowboy::model::SessionOrigin::Web,
        agent_session_id: None,
        system: false,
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
        context_used: 0,
        context_size: 0,
        usage: None,
        awaiting: None,
        attention: cowboy::model::SessionAttention::default(),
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
        prompts_held_since_ms: None,
        next_schedule_ms: None,
        owner_user_id: None,
        owner_username: None,
        trashed_at_ms: None,
    };
    meta.agent_session_id = Some("initial".to_owned());

    let mut reducer = EventReducer::default();
    let ok = background_jobs::apply_store_batch(
        &store,
        &mut reducer,
        vec![
            StoreWrite::InsertSession(Box::new(meta)),
            StoreWrite::UpdateStatus {
                session_id: "sess-batch".to_owned(),
                status: Status::Running,
            },
            StoreWrite::SetAgentSessionId {
                session_id: "sess-batch".to_owned(),
                agent_session_id: Some("old-native".to_owned()),
            },
            StoreWrite::AppendEvent(Envelope {
                session_id: "sess-batch".to_owned(),
                seq: 1,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "agent_message_chunk",
                        "messageId": "m1",
                        "content": {"type": "text", "text": "hi"}
                    }),
                },
                cmid: None,
            }),
            StoreWrite::UpdateStatus {
                session_id: "sess-batch".to_owned(),
                status: Status::Busy,
            },
            StoreWrite::UpdateConfigOptions {
                session_id: "sess-batch".to_owned(),
                options: serde_json::json!([{"id": "mode", "value": "auto"}]),
            },
            StoreWrite::UpdateSessionUsage {
                session_id: "sess-batch".to_owned(),
                usage: Some(crate::agent_model::SessionUsage {
                    used: 500,
                    size: 100_000,
                    raw: serde_json::json!({}),
                    observed_at_ms: 10,
                    compacted_at_ms: None,
                }),
            },
            // ClearAgentSession must flush prior `old-native` before clearing,
            // and subsequent `new-native` must win.
            StoreWrite::ClearAgentSession {
                session_id: "sess-batch".to_owned(),
                fence_key: "session_cleared_native:sess-batch".to_owned(),
                fence: serde_json::json!(["old-native"]),
            },
            StoreWrite::SetAgentSessionId {
                session_id: "sess-batch".to_owned(),
                agent_session_id: Some("new-native".to_owned()),
            },
        ],
    )
    .await;
    assert!(ok, "store batch should succeed");

    let loaded = store.load_all().await.expect("load sessions");
    let row = loaded
        .iter()
        .find(|row| row.meta.id == "sess-batch")
        .expect("session persisted");
    assert_eq!(row.meta.status, Status::Busy);
    assert_eq!(row.meta.agent_session_id.as_deref(), Some("new-native"));
    assert_eq!(row.meta.context_used, 500);
    assert_eq!(
        row.config_options,
        Some(serde_json::json!([{"id": "mode", "value": "auto"}]))
    );
    let (events, _, _) = store
        .history_page("sess-batch", 100, 20)
        .await
        .expect("history");
    assert_eq!(events.len(), 1);

    // ClearEvents after buffered SetAgentSessionId must leave agent_session_id NULL.
    let ok = background_jobs::apply_store_batch(
        &store,
        &mut reducer,
        vec![
            StoreWrite::SetAgentSessionId {
                session_id: "sess-batch".to_owned(),
                agent_session_id: Some("stale-before-clear".to_owned()),
            },
            StoreWrite::ClearEvents {
                session_id: "sess-batch".to_owned(),
                calls_before_ms: i64::MAX,
                fence: Some((
                    "session_cleared_native:sess-batch".to_owned(),
                    serde_json::json!(["stale-before-clear"]),
                )),
                ack_id: None,
                turn_lost: None,
                cleared_worker: None,
            },
        ],
    )
    .await;
    assert!(ok);
    let loaded = store.load_all().await.expect("load sessions after clear");
    let row = loaded
        .iter()
        .find(|row| row.meta.id == "sess-batch")
        .expect("session after clear");
    assert_eq!(row.meta.agent_session_id, None);
    let (events, _, _) = store
        .history_page("sess-batch", 100, 20)
        .await
        .expect("history after clear");
    assert!(events.is_empty());
}

#[tokio::test]
async fn store_writer_flushes_metadata_before_turn_end_and_before_fork_setting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("writer-order.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite");
    store.migrate().await.expect("migrate");

    let meta = cowboy::core::SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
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
        id: "sess-order".to_owned(),
        created_at_ms: None,
        provider: "antigravity".to_owned(),
        provider_version: "0.2.47".to_owned(),
        provider_generation_digest: "sha256:test".to_owned(),
        provider_auth_generation: Some(1),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".to_owned(),
        title: "order".to_owned(),
        status: Status::Starting,
        origin: cowboy::model::SessionOrigin::Web,
        agent_session_id: None,
        system: false,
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
        context_used: 0,
        context_size: 0,
        usage: None,
        awaiting: None,
        attention: cowboy::model::SessionAttention::default(),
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
        prompts_held_since_ms: None,
        next_schedule_ms: None,
        owner_user_id: None,
        owner_username: None,
        trashed_at_ms: None,
    };

    let mut reducer = EventReducer::default();
    let ok = background_jobs::apply_store_batch(
        &store,
        &mut reducer,
        vec![
            StoreWrite::InsertSession(Box::new(meta)),
            // Pre-TurnEnd ConfigOptions must commit before TurnEnd, while
            // post-TurnEnd ConfigOptions must wait until TurnEnd commits.
            StoreWrite::UpdateConfigOptions {
                session_id: "sess-order".to_owned(),
                options: serde_json::json!([{"id": "model", "currentValue": "model-a"}]),
            },
            StoreWrite::AppendEvent(Envelope {
                session_id: "sess-order".to_owned(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "end_turn".to_owned(),
                    usage: Some(crate::runtime_wire::TurnUsage {
                        total_tokens: 120,
                        input_tokens: 100,
                        output_tokens: 20,
                        cached_input_tokens: Some(40),
                        uncached_input_tokens: Some(60),
                        cache_write_tokens: None,
                        reasoning_tokens: None,
                    }),
                },
                cmid: None,
            }),
            StoreWrite::UpdateConfigOptions {
                session_id: "sess-order".to_owned(),
                options: serde_json::json!([{"id": "model", "currentValue": "model-b"}]),
            },
            StoreWrite::SetAgentSessionId {
                session_id: "sess-order".to_owned(),
                agent_session_id: Some("fork-native-1".to_owned()),
            },
            StoreWrite::PutSetting {
                key: "session_fork:sess-order".to_owned(),
                value: serde_json::json!({"state": "ready"}),
            },
        ],
    )
    .await;
    assert!(ok, "ordered batch must succeed");

    let loaded = store.load_all().await.expect("load sessions");
    let row = loaded
        .iter()
        .find(|row| row.meta.id == "sess-order")
        .expect("session persisted");
    assert_eq!(row.meta.agent_session_id.as_deref(), Some("fork-native-1"));
    assert_eq!(
        row.config_options,
        Some(serde_json::json!([{"id": "model", "currentValue": "model-b"}]))
    );
    let settings = store.load_settings().await.expect("load settings");
    assert_eq!(
        settings
            .iter()
            .find(|(key, _)| key == "session_fork:sess-order")
            .map(|(_, value)| value),
        Some(&serde_json::json!({"state": "ready"}))
    );
    let cache_metrics = store
        .session_cache_metrics(
            "sess-order",
            None,
            "antigravity",
            crate::provider_account::ProviderAccountId::default().as_str(),
            10,
        )
        .await
        .expect("load session cache metrics");
    assert_eq!(cache_metrics.recent_turns.len(), 1);
    assert_eq!(
        cache_metrics.recent_turns[0].model.as_deref(),
        Some("model-a"),
        "TurnEnd must project with pre-TurnEnd ConfigOptions, not post-TurnEnd ConfigOptions"
    );
}

pub(super) fn test_session_meta(id: &str) -> cowboy::model::SessionMeta {
    cowboy::model::SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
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
        id: id.to_owned(),
        created_at_ms: None,
        provider: "antigravity".to_owned(),
        provider_version: "0.2.47".to_owned(),
        provider_generation_digest: "gen".to_owned(),
        provider_auth_generation: None,
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".to_owned(),
        title: id.to_owned(),
        status: Status::Starting,
        origin: cowboy::model::SessionOrigin::Web,
        agent_session_id: None,
        system: false,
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
        context_used: 0,
        context_size: 0,
        usage: None,
        awaiting: None,
        attention: cowboy::model::SessionAttention::default(),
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
        prompts_held_since_ms: None,
        next_schedule_ms: None,
        owner_user_id: None,
        owner_username: None,
        trashed_at_ms: None,
    }
}

#[tokio::test]
async fn store_writer_preserves_fifo_barrier_across_failed_event_batch_and_lineage_freeze() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-fifo.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    // Session A starts missing so Events(A) fails transiently, while
    // InsertSession(B) and Events(B) arrive behind it.
    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let acks = crate::core::StoreAckSink::default();
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown_rx,
        Some(acks.clone()),
    ));

    let meta_a = test_session_meta("sess-a");
    let meta_b = test_session_meta("sess-b");
    let turn_usage = crate::runtime_wire::TurnUsage {
        total_tokens: 120,
        input_tokens: 100,
        output_tokens: 20,
        cached_input_tokens: Some(40),
        uncached_input_tokens: Some(60),
        cache_write_tokens: None,
        reasoning_tokens: None,
    };

    let turn = |sid: &str, seq: u64, usage: Option<crate::runtime_wire::TurnUsage>| {
        StoreWrite::AppendEvent(Envelope {
            session_id: sid.to_owned(),
            seq,
            event: Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage,
            },
            cmid: None,
        })
    };
    let model = |sid: &str, name: &str| StoreWrite::UpdateConfigOptions {
        session_id: sid.to_owned(),
        options: serde_json::json!([{"id": "model", "currentValue": name}]),
    };
    assert!(tx.send(turn("sess-a", 1, None)));
    assert!(tx.send(StoreWrite::InsertSession(Box::new(meta_b))));
    assert!(tx.send(model("sess-b", "model-a")));
    assert!(tx.send(turn("sess-b", 1, Some(turn_usage))));
    assert!(tx.send(model("sess-b", "model-b")));
    assert!(tx.send(turn("sess-b", 2, Some(turn_usage))));

    // Give the initial batch time to fail on missing sess-a so the queue holds
    // [Events(A), Other(InsertSession(B)), Metadata(model-a), Events(B#1), Metadata(model-b), Events(B#2)].
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    // Now repair sess-a in the database; idle retry + FreezeLineagePrefix must
    // drain everything strictly in FIFO order.
    store.insert_session(&meta_a).await.expect("insert sess-a");

    let (freeze_id, freeze_rx) = acks.allocate();
    assert!(tx.send(StoreWrite::FreezeLineagePrefix {
        session_id: "sess-b".to_owned(),
        before_seq: 3,
        ack_id: Some(freeze_id),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), freeze_rx)
            .await
            .expect("freeze ack did not time out")
            .expect("freeze ack channel open"),
        Ok(true)
    );

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.expect("writer exited cleanly");

    let metrics = store
        .session_cache_metrics(
            "sess-b",
            None,
            "antigravity",
            crate::provider_account::ProviderAccountId::default().as_str(),
            10,
        )
        .await
        .expect("session cache metrics");
    let mut turns = metrics.recent_turns;
    turns.sort_by_key(|turn| turn.turn_end_seq);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].model.as_deref(), Some("model-a"));
    assert_eq!(turns[1].model.as_deref(), Some("model-b"));
}

#[tokio::test]
async fn store_writer_insert_retry_and_terminal_conflict_do_not_stall_peers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-insert-conflict.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    let existing = test_session_meta("sess-existing");
    store
        .insert_session(&existing)
        .await
        .expect("seed existing");
    let mut conflicting = existing.clone();
    conflicting.cwd = "/conflicting".to_owned();
    let peer = test_session_meta("sess-peer");

    let mut reducer = EventReducer::default();
    // 1. Idempotent retry of the already-committed session succeeds cleanly.
    assert!(
        background_jobs::apply_store_batch(
            &store,
            &mut reducer,
            vec![StoreWrite::InsertSession(Box::new(existing))],
        )
        .await
    );
    // 2. A terminally conflicting InsertSession reports failure (so health degrades)
    //    yet is dropped so subsequent peer writes and settings still commit.
    let ok = background_jobs::apply_store_batch(
        &store,
        &mut reducer,
        vec![
            StoreWrite::InsertSession(Box::new(conflicting)),
            StoreWrite::InsertSession(Box::new(peer)),
            StoreWrite::PutSetting {
                key: "session_fork:sess-peer".to_owned(),
                value: serde_json::json!({"ok": true}),
            },
        ],
    )
    .await;
    assert!(!ok, "terminal conflict must report batch failure");
    let loaded = store.load_all().await.expect("load sessions");
    assert!(loaded.iter().any(|row| row.meta.id == "sess-peer"));
    assert_eq!(
        store
            .get_setting("session_fork:sess-peer")
            .await
            .expect("get_setting"),
        Some(serde_json::json!({"ok": true}))
    );
}

#[tokio::test]
async fn scoped_prompt_evidence_does_not_bypass_a_global_predecessor() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().to_owned())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .insert_session(&test_session_meta("sess-target"))
        .await
        .unwrap();
    store
        .execute_sql_for_test(
            "CREATE TRIGGER test_global_setting_fault BEFORE INSERT ON settings
         BEGIN SELECT RAISE(ABORT, 'simulated unavailable global write'); END;",
        )
        .await
        .unwrap();
    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let hub = crate::core::Hub::with_store(Some(tx.clone()));
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown,
        Some(hub.store_ack_sink()),
    ));
    // Fork topology remains a global ordering dependency even when the
    // setting key names the target Session.
    assert!(tx.send(StoreWrite::PutSetting {
        key: "session_fork:sess-target".into(),
        value: serde_json::json!({"ok": true})
    }));
    assert!(tx.send(StoreWrite::AppendEvent(Envelope {
        session_id: "sess-target".into(),
        seq: 1,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None
        },
    })));
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            hub.session_store_barrier("sess-target").unwrap()
        )
        .await
        .unwrap()
        .unwrap()
        .is_err()
    );
    store
        .execute_sql_for_test("DROP TRIGGER test_global_setting_fault")
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            hub.session_store_barrier("sess-target").unwrap()
        )
        .await
        .unwrap()
        .unwrap(),
        Ok(true)
    );
    assert_eq!(
        store.get_setting("session_fork:sess-target").await.unwrap(),
        Some(serde_json::json!({"ok": true}))
    );
    stop.send(true).unwrap();
    writer.await.unwrap();
}

#[tokio::test]
async fn store_writer_clear_commits_while_unrelated_lane_is_unavailable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-clear-fifo.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    let meta_b = test_session_meta("sess-b");
    store.insert_session(&meta_b).await.expect("insert sess-b");
    let mut reducer = EventReducer::default();
    assert!(
        background_jobs::apply_store_batch(
            &store,
            &mut reducer,
            vec![StoreWrite::AppendEvent(Envelope {
                session_id: "sess-b".to_owned(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "end_turn".to_owned(),
                    usage: None,
                },
                cmid: None,
            })],
        )
        .await
    );

    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let acks = crate::core::StoreAckSink::default();
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown_rx,
        Some(acks.clone()),
    ));

    // Missing sess-a cannot block the independent sess-b Clear.
    assert!(tx.send(StoreWrite::AppendEvent(Envelope {
        session_id: "sess-a".to_owned(),
        seq: 1,
        event: Event::TurnEnd {
            stop_reason: "end_turn".to_owned(),
            usage: None,
        },
        cmid: None,
    })));
    let (clear_id, clear_rx) = acks.allocate();
    assert!(tx.send(StoreWrite::ClearEvents {
        session_id: "sess-b".to_owned(),
        calls_before_ms: i64::MAX,
        fence: None,
        turn_lost: None,
        cleared_worker: None,
        ack_id: Some(clear_id),
    }));
    let clear_result = tokio::time::timeout(std::time::Duration::from_secs(5), clear_rx)
        .await
        .expect("clear ack did not time out")
        .expect("clear ack channel open");
    assert_eq!(clear_result, Ok(true), "independent sess-b Clear committed");

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.expect("writer exited");
    let (_, event_count, _) = store.storage_metrics().await.expect("storage_metrics");
    assert_eq!(event_count, 0, "sess-b transcript must be durably cleared");
}

#[tokio::test]
async fn store_writer_quarantines_conflicting_session_so_existing_row_is_never_mutated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-quarantine.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    let mut existing = test_session_meta("sess-victim");
    existing.title = "original-title".to_owned();
    existing.agent_session_id = Some("native-original".to_owned());
    store
        .insert_session(&existing)
        .await
        .expect("seed existing");
    store
        .update_agent_session_id("sess-victim", Some("native-original"))
        .await
        .expect("seed native id");
    let mut reducer = EventReducer::default();
    assert!(
        background_jobs::apply_store_batch(
            &store,
            &mut reducer,
            vec![StoreWrite::AppendEvent(Envelope {
                session_id: "sess-victim".to_owned(),
                seq: 1,
                event: Event::TurnEnd {
                    stop_reason: "end_turn".to_owned(),
                    usage: None,
                },
                cmid: None,
            })],
        )
        .await
    );

    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let acks = crate::core::StoreAckSink::default();
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown_rx,
        Some(acks.clone()),
    ));

    let mut conflicting = existing.clone();
    conflicting.cwd = "/hijacked".to_owned();
    let peer = test_session_meta("sess-peer-ok");
    let (clear_id, clear_rx) = acks.allocate();
    let (barrier_id, barrier_rx) = acks.allocate();

    assert!(tx.send(StoreWrite::InsertSession(Box::new(conflicting))));
    assert!(tx.send(StoreWrite::UpdateStatus {
        session_id: "sess-victim".to_owned(),
        status: Status::Busy,
    }));
    assert!(tx.send(StoreWrite::SetAgentSessionId {
        session_id: "sess-victim".to_owned(),
        agent_session_id: Some("native-hijacked".to_owned()),
    }));
    assert!(tx.send(StoreWrite::UpdateTitle {
        session_id: "sess-victim".to_owned(),
        title: "hijacked-title".to_owned(),
    }));
    assert!(tx.send(StoreWrite::AppendEvent(Envelope {
        session_id: "sess-victim".to_owned(),
        seq: 2,
        event: Event::TurnEnd {
            stop_reason: "end_turn".to_owned(),
            usage: None,
        },
        cmid: None,
    })));
    assert!(tx.send(StoreWrite::PutSetting {
        key: "session_fork:sess-victim".to_owned(),
        value: serde_json::json!({"hijacked": true}),
    }));
    assert!(tx.send(StoreWrite::ClearEvents {
        session_id: "sess-victim".to_owned(),
        calls_before_ms: i64::MAX,
        fence: None,
        turn_lost: None,
        cleared_worker: None,
        ack_id: Some(clear_id),
    }));
    assert!(tx.send(StoreWrite::InsertSession(Box::new(peer))));
    assert!(tx.send(StoreWrite::Barrier {
        session_id: None,
        beside_ledger: false,
        ack_id: Some(barrier_id),
    }));

    let clear_res = tokio::time::timeout(std::time::Duration::from_secs(5), clear_rx)
        .await
        .expect("clear ack returned")
        .expect("clear channel open");
    assert!(
        clear_res.is_err(),
        "ClearEvents for quarantined session must fail and not touch existing row"
    );
    let barrier_res = tokio::time::timeout(std::time::Duration::from_secs(5), barrier_rx)
        .await
        .expect("barrier ack returned")
        .expect("barrier channel open");
    assert!(
        barrier_res.is_ok(),
        "peer writes behind quarantine must commit"
    );

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.expect("writer exited");

    let loaded = store.load_all().await.expect("load_all");
    let victim = loaded
        .iter()
        .find(|row| row.meta.id == "sess-victim")
        .expect("existing victim row intact");
    assert_eq!(victim.meta.title, "original-title");
    assert_eq!(victim.meta.status, existing.status);
    assert_eq!(
        victim.meta.agent_session_id.as_deref(),
        Some("native-original")
    );
    assert_eq!(
        victim.events.len(),
        1,
        "hijacked seq 2 must not be persisted"
    );
    assert_eq!(
        store
            .get_setting("session_fork:sess-victim")
            .await
            .expect("get_setting"),
        None,
        "session-scoped setting for quarantined session must not persist"
    );
    assert!(
        loaded.iter().any(|row| row.meta.id == "sess-peer-ok"),
        "peer session must still commit cleanly"
    );
}

#[tokio::test]
async fn store_writer_drops_terminal_validation_and_isolates_repeated_fk_poison() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-poison-recovery.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    let healthy = test_session_meta("sess-healthy");
    store
        .insert_session(&healthy)
        .await
        .expect("insert healthy session");

    // 1. Unsupported setting key is immediately terminal and does not stall peers.
    let mut reducer = EventReducer::default();
    let ok = background_jobs::apply_store_batch(
        &store,
        &mut reducer,
        vec![
            StoreWrite::PutSetting {
                key: "retired.unsupported.key".to_owned(),
                value: serde_json::json!(true),
            },
            StoreWrite::PutSetting {
                key: "session_fork:sess-healthy".to_owned(),
                value: serde_json::json!({"ok": true}),
            },
        ],
    )
    .await;
    assert!(!ok, "unsupported setting key reports failure");
    assert_eq!(
        store
            .get_setting("session_fork:sess-healthy")
            .await
            .expect("get_setting"),
        Some(serde_json::json!({"ok": true}))
    );

    // 2. Repeated FK failure on a deleted session in a mixed event batch and a
    //    non-event write (UpsertWakeup) isolates & drops only the poisoned
    //    session after MAX_NON_TRANSIENT_HEAD_FAILURES drains while committing
    //    healthy peer events and subsequent barriers.
    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let acks = crate::core::StoreAckSink::default();
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown_rx,
        Some(acks.clone()),
    ));

    assert!(tx.send(StoreWrite::AppendEvent(Envelope {
        session_id: "sess-deleted".to_owned(),
        seq: 1,
        event: Event::TurnEnd {
            stop_reason: "end_turn".to_owned(),
            usage: None,
        },
        cmid: None,
    })));
    assert!(tx.send(StoreWrite::AppendEvent(Envelope {
        session_id: "sess-healthy".to_owned(),
        seq: 1,
        event: Event::TurnEnd {
            stop_reason: "end_turn".to_owned(),
            usage: None,
        },
        cmid: None,
    })));
    assert!(tx.send(StoreWrite::UpsertWakeup {
        session_id: "sess-deleted".to_owned(),
        fire_at_ms: 12345,
        prompt: "orphan wakeup".to_owned(),
        generation: 1,
        ack_id: None,
    }));
    assert!(tx.send(StoreWrite::UpdateTitle {
        session_id: "sess-healthy".to_owned(),
        title: "recovered-after-fk-poison".to_owned(),
    }));

    // Wait up to 12s for idle retry cycles to isolate and clear both poisoned units.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        let loaded = store.load_all().await.expect("load_all");
        let row = loaded
            .iter()
            .find(|r| r.meta.id == "sess-healthy")
            .expect("healthy row");
        if row.meta.title == "recovered-after-fk-poison" && row.events.len() == 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for store_writer to recover from repeated FK poison: title={} events={}",
            row.meta.title,
            row.events.len()
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.expect("writer exited");
}

#[tokio::test]
async fn store_writer_never_drops_writes_on_unclassified_global_db_fault() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-global-fault.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    for id in ["sess-g1", "sess-g2"] {
        store
            .insert_session(&test_session_meta(id))
            .await
            .expect("insert session");
    }
    // Inject a non-allowlisted global fault on ALL event inserts (SQLITE_CONSTRAINT_TRIGGER
    // code 1811: outside is_transient_store_error, is_terminal_store_write_error, and FK).
    store
        .execute_sql_for_test(
            "CREATE TRIGGER test_global_event_fault BEFORE INSERT ON events              BEGIN SELECT RAISE(ABORT, 'simulated global db fault'); END;",
        )
        .await
        .expect("create fault trigger");

    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let acks = crate::core::StoreAckSink::default();
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown_rx,
        Some(acks.clone()),
    ));

    for sid in ["sess-g1", "sess-g2"] {
        assert!(tx.send(StoreWrite::AppendEvent(Envelope {
            session_id: sid.to_owned(),
            seq: 1,
            event: Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            cmid: None,
        })));
    }
    // Drive > MAX_FK_HEAD_FAILURES barrier drains while the global fault is active.
    for _ in 0..5 {
        let (bid, brx) = acks.allocate();
        assert!(tx.send(StoreWrite::Barrier {
            session_id: None,
            beside_ledger: false,
            ack_id: Some(bid)
        }));
        let res = tokio::time::timeout(std::time::Duration::from_secs(5), brx)
            .await
            .expect("barrier returned")
            .expect("channel open");
        assert!(res.is_err(), "barrier must fail while global fault holds");
    }

    // Clear the global fault; BOTH sessions' queued events must still commit intact.
    store
        .execute_sql_for_test("DROP TRIGGER test_global_event_fault;")
        .await
        .expect("drop fault trigger");
    let (ok_bid, ok_brx) = acks.allocate();
    assert!(tx.send(StoreWrite::Barrier {
        session_id: None,
        beside_ledger: false,
        ack_id: Some(ok_bid),
    }));
    let ok_res = tokio::time::timeout(std::time::Duration::from_secs(10), ok_brx)
        .await
        .expect("recovery barrier returned")
        .expect("channel open");
    assert!(
        ok_res.is_ok(),
        "recovery barrier must succeed once global fault clears"
    );

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.expect("writer exited");

    let loaded = store.load_all().await.expect("load_all");
    for sid in ["sess-g1", "sess-g2"] {
        let row = loaded
            .iter()
            .find(|r| r.meta.id == sid)
            .expect("session row");
        assert_eq!(
            row.events.len(),
            1,
            "session {sid} must not lose queued events during unclassified global DB fault"
        );
    }
}

#[tokio::test]
async fn freeze_lineage_prefix_fails_ack_when_target_session_events_were_dropped_as_poisoned() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("store-freeze-lost.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .expect("connect sqlite store");
    store.migrate().await.expect("migrate");

    let health = Arc::new(PersistenceHealth::default());
    let (tx, rx) = crate::core::StoreSink::channel(64, health.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let acks = crate::core::StoreAckSink::default();
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown_rx,
        Some(acks.clone()),
    ));

    // Missing session has events 5 and 20 dropped in a PRIOR drain (spanning
    // before_seq = 10); a later FreezeLineagePrefix{before_seq: 10} must STILL
    // fail because min_seq (5) < before_seq (10).
    for seq in [5u64, 20] {
        assert!(tx.send(StoreWrite::AppendEvent(Envelope {
            session_id: "sess-ghost".to_owned(),
            seq,
            event: Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            cmid: None,
        })));
    }
    // 3 barriers ensure the poisoned batch is already dropped in a prior drain
    // before FreezeLineagePrefix even arrives.
    for _ in 0..3 {
        let (bid, brx) = acks.allocate();
        assert!(tx.send(StoreWrite::Barrier {
            session_id: None,
            beside_ledger: false,
            ack_id: Some(bid)
        }));
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), brx)
            .await
            .expect("barrier returned");
    }
    let (freeze_id, freeze_rx) = acks.allocate();
    assert!(tx.send(StoreWrite::FreezeLineagePrefix {
        session_id: "sess-ghost".to_owned(),
        before_seq: 10,
        ack_id: Some(freeze_id),
    }));
    let freeze_res = tokio::time::timeout(std::time::Duration::from_secs(5), freeze_rx)
        .await
        .expect("freeze ack returned")
        .expect("freeze channel open");
    assert!(
        freeze_res.is_err(),
        "FreezeLineagePrefix must fail when target session's prefix events were dropped as poisoned"
    );
    let (evidence_id, evidence_rx) = acks.allocate();
    assert!(tx.send(StoreWrite::Barrier {
        session_id: Some("sess-ghost".to_owned()),
        beside_ledger: false,
        ack_id: Some(evidence_id),
    }));
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(5), evidence_rx)
            .await
            .expect("evidence fence returned")
            .expect("evidence channel open")
            .is_err(),
        "a scoped evidence read must not acknowledge an already-lost target write"
    );

    // Also verify a coalesced multi-session Events unit where EVERY session is
    // FK-poisoned drops all poisoned slices instead of wedging healthy writes behind it.
    let peer = test_session_meta("sess-healthy-after-multi-poison");
    store.insert_session(&peer).await.expect("insert peer");
    for ghost in ["sess-ghost-a", "sess-ghost-b"] {
        assert!(tx.send(StoreWrite::AppendEvent(Envelope {
            session_id: ghost.to_owned(),
            seq: 1,
            event: Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            cmid: None,
        })));
    }
    assert!(tx.send(StoreWrite::UpdateTitle {
        session_id: "sess-healthy-after-multi-poison".to_owned(),
        title: "unblocked-after-multi-poison".to_owned(),
    }));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        let loaded = store.load_all().await.expect("load_all");
        let row = loaded
            .iter()
            .find(|r| r.meta.id == "sess-healthy-after-multi-poison")
            .expect("peer row");
        if row.meta.title == "unblocked-after-multi-poison" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "all-poisoned multi-session unit must not wedge peer writes behind it"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.expect("writer exited");
}

#[tokio::test]
async fn native_conversation_purge_conflict_isolates_conflicting_session_without_stalling_peers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let store = Store::connect(
        &format!("sqlite://{}?mode=rwc", db.display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let acct = uuid::Uuid::new_v4().to_string();
    let purging_uuid = uuid::Uuid::new_v4().to_string();
    let peer_uuid = uuid::Uuid::new_v4().to_string();

    let make_ag = |id: &str| {
        let mut meta = test_session_meta(id);
        meta.provider = "antigravity".to_owned();
        meta.provider_account_id = acct.clone().try_into().unwrap();
        meta
    };
    store.insert_session(&make_ag("sess-del")).await.unwrap();
    store
        .update_agent_session_id("sess-del", Some(&purging_uuid))
        .await
        .unwrap();
    store.delete_session("sess-del").await.unwrap();
    assert_eq!(store.purge_deleted(0).await.unwrap(), 1);
    let op_id = store
        .list_due_native_conversation_purges(i64::MAX, 16)
        .await
        .unwrap()[0]
        .operation_id
        .clone();
    let claim = store
        .claim_native_conversation_purge(
            &op_id,
            chrono::Utc::now().timestamp_millis() + 1_000,
            crate::store::native_conversation_purges::PURGE_CLAIM_LEASE_MS,
        )
        .await
        .unwrap();
    assert!(matches!(
        claim,
        crate::store::native_conversation_purges::NativeConversationPurgeClaim::Claimed { .. }
    ));

    store
        .insert_session(&make_ag("sess-conflict"))
        .await
        .unwrap();
    store
        .insert_session(&make_ag("sess-healthy"))
        .await
        .unwrap();

    let mut reducer = EventReducer::default();
    // Same batch carries:
    // - sess-conflict: conflicting root agent_session_id + healthy status update,
    //   PLUS a healthy transcript chunk (seq 1), blocked subagent update (seq 2),
    //   and healthy TurnEnd with usage (seq 3) in the SAME session event slice!
    // - sess-healthy: healthy peer metadata + event + title.
    let writes = vec![
        StoreWrite::SetAgentSessionId {
            session_id: "sess-conflict".to_owned(),
            agent_session_id: Some(purging_uuid.clone()),
        },
        StoreWrite::UpdateStatus {
            session_id: "sess-conflict".to_owned(),
            status: Status::Busy,
        },
        StoreWrite::SetAgentSessionId {
            session_id: "sess-healthy".to_owned(),
            agent_session_id: Some(peer_uuid.clone()),
        },
        StoreWrite::AppendEvent(Envelope {
            session_id: "sess-conflict".to_owned(),
            seq: 1,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "same-session-healthy-chunk"},
                }),
            },
            cmid: None,
        }),
        StoreWrite::AppendEvent(Envelope {
            session_id: "sess-conflict".to_owned(),
            seq: 2,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "cowboy_subagent",
                    "sessionId": purging_uuid,
                }),
            },
            cmid: None,
        }),
        StoreWrite::AppendEvent(Envelope {
            session_id: "sess-conflict".to_owned(),
            seq: 3,
            event: Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: Some(crate::agent_model::TurnUsage {
                    total_tokens: 150,
                    input_tokens: 100,
                    output_tokens: 50,
                    cached_input_tokens: Some(80),
                    uncached_input_tokens: Some(20),
                    cache_write_tokens: Some(0),
                    reasoning_tokens: None,
                }),
            },
            cmid: None,
        }),
        StoreWrite::AppendEvent(Envelope {
            session_id: "sess-healthy".to_owned(),
            seq: 1,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "healthy-persisted"},
                }),
            },
            cmid: None,
        }),
        StoreWrite::PutSetting {
            key: "session_fork:sess-conflict".to_owned(),
            value: serde_json::json!({
                "source_session_id": "sess-conflict",
                "source_agent_session_id": purging_uuid,
                "state": "pending",
            }),
        },
        StoreWrite::UpdateTitle {
            session_id: "sess-healthy".to_owned(),
            title: "healthy-after-purge-conflict".to_owned(),
        },
    ];
    let _ = apply_store_batch(&store, &mut reducer, writes).await;

    let loaded = store.load_all().await.unwrap();
    let healthy = loaded
        .iter()
        .find(|row| row.meta.id == "sess-healthy")
        .expect("healthy session");
    assert_eq!(
        healthy.meta.agent_session_id.as_deref(),
        Some(peer_uuid.as_str())
    );
    assert_eq!(healthy.meta.title, "healthy-after-purge-conflict");
    assert_eq!(healthy.events.len(), 1);

    let conflict = loaded
        .iter()
        .find(|row| row.meta.id == "sess-conflict")
        .expect("conflict session");
    assert_eq!(conflict.meta.agent_session_id, None);
    assert_eq!(
        conflict.meta.status,
        Status::Busy,
        "R3-F2: non-conflicting metadata fields in same session must persist"
    );
    let seqs: Vec<u64> = conflict.events.iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        vec![1, 3],
        "R3-F2: healthy chunk (seq 1) and TurnEnd (seq 3) in same session must persist while blocked subagent (seq 2) is isolated and dropped"
    );
    assert_eq!(
        store
            .transcript_anchor(
                "sess-conflict",
                &format!(
                    "{}{purging_uuid}",
                    crate::transcript_anchors::SUBAGENT_PREFIX
                ),
            )
            .await
            .unwrap(),
        None,
        "R3-F2: blocked subagent anchor must not persist"
    );
    let cache = store
        .session_cache_metrics("sess-conflict", None, "antigravity", &acct, 10)
        .await
        .unwrap();
    assert_eq!(
        cache.totals.total_turns, 1,
        "R3-F2: TurnEnd projection (turn_cache_facts) for healthy seq 3 must persist"
    );
}

#[tokio::test]
async fn r4_f6_blocked_root_id_falls_back_to_preceding_healthy_root_update() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let store = Store::connect(
        &format!("sqlite://{}?mode=rwc", db.display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let acct = uuid::Uuid::new_v4().to_string();
    let purging_uuid = uuid::Uuid::new_v4().to_string();
    let healthy_uuid = uuid::Uuid::new_v4().to_string();

    let make_ag = |id: &str| {
        let mut meta = test_session_meta(id);
        meta.provider = "antigravity".to_owned();
        meta.provider_account_id = acct.clone().try_into().unwrap();
        meta
    };

    store
        .insert_session(&make_ag("sess-deleted-r4f6"))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-deleted-r4f6", Some(&purging_uuid))
        .await
        .unwrap();
    store.delete_session("sess-deleted-r4f6").await.unwrap();
    assert_eq!(store.purge_deleted(0).await.unwrap(), 1);
    let due = store
        .list_due_native_conversation_purges(i64::MAX, 10)
        .await
        .unwrap();
    assert!(matches!(
        store
            .claim_native_conversation_purge(
                &due[0].operation_id,
                chrono::Utc::now().timestamp_millis() + 1_000,
                crate::store::native_conversation_purges::PURGE_CLAIM_LEASE_MS,
            )
            .await
            .unwrap(),
        crate::store::native_conversation_purges::NativeConversationPurgeClaim::Claimed { .. }
    ));

    store
        .insert_session(&make_ag("sess-root-fallback"))
        .await
        .unwrap();

    // Two adjacent coalesced SetAgentSessionId writes: healthy first, blocked second.
    let mut reducer = EventReducer::default();
    let writes = vec![
        StoreWrite::SetAgentSessionId {
            session_id: "sess-root-fallback".into(),
            agent_session_id: Some(healthy_uuid.clone()),
        },
        StoreWrite::SetAgentSessionId {
            session_id: "sess-root-fallback".into(),
            agent_session_id: Some(purging_uuid.clone()),
        },
        StoreWrite::UpdateStatus {
            session_id: "sess-root-fallback".into(),
            status: Status::Busy,
        },
    ];
    let _ = apply_store_batch(&store, &mut reducer, writes).await;

    let loaded = store.load_all().await.unwrap();
    let row = loaded
        .iter()
        .find(|r| r.meta.id == "sess-root-fallback")
        .expect("session present");
    assert_eq!(
        row.meta.agent_session_id.as_deref(),
        Some(healthy_uuid.as_str()),
        "R4-F6: preceding healthy root update must survive when a later coalesced root ID is purge-fenced"
    );
    assert_eq!(row.meta.status, Status::Busy);
}

#[tokio::test]
async fn store_writer_rollback_provider_drains_fifo_and_enforces_expected_target() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let store = Store::connect(
        &format!("sqlite://{}?mode=rwc", db.display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();

    let account: crate::provider_account::ProviderAccountId =
        uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let mut initial = test_session_meta("sess-rollback-fifo");
    initial.provider = "codex".to_owned();
    initial.provider_account_id = account.clone();
    initial.provider_auth_generation = Some(2);
    initial.provider_version = "3.6.56".to_owned();
    initial.provider_generation_digest = "sha256:old".to_owned();
    store.insert_session(&initial).await.unwrap();

    let health = std::sync::Arc::new(PersistenceHealth::default());
    let (tx, rx) = StoreSink::channel(32, std::sync::Arc::clone(&health));
    let acks = crate::core::StoreAckSink::default();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let writer = tokio::spawn(run_store_writer_with_acks(
        store.clone(),
        rx,
        std::sync::Arc::clone(&health),
        shutdown_rx,
        Some(acks.clone()),
    ));

    // Enqueue ReloadProvider(3.6.58) followed immediately by acknowledged
    // RollbackProvider(3.6.56, expected_target=3.6.58): FIFO drain applies
    // 3.6.58 first, then rolls back to 3.6.56 and confirms Ok(true).
    let mut target = initial.clone();
    target.provider_version = "3.6.58".to_owned();
    target.provider_generation_digest = "sha256:new".to_owned();
    assert!(tx.send(StoreWrite::ReloadProvider(Box::new(target.clone()))));

    let (ack1, rx1) = acks.allocate();
    assert!(tx.send(StoreWrite::RollbackProvider {
        meta: Box::new(initial.clone()),
        expected_target_version: "3.6.58".to_owned(),
        expected_target_digest: "sha256:new".to_owned(),
        ack_id: Some(ack1),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx1)
            .await
            .unwrap()
            .unwrap(),
        Ok(true)
    );
    let loaded = store.load_all().await.unwrap();
    let row = loaded
        .iter()
        .find(|r| r.meta.id == "sess-rollback-fifo")
        .unwrap();
    assert_eq!(row.meta.provider_version, "3.6.56");
    assert_eq!(row.meta.provider_generation_digest, "sha256:old");

    // Advance to 3.6.59, then send RollbackProvider expecting 3.6.58: MUST
    // return Ok(false) and leave 3.6.59 untouched!
    let mut third = initial.clone();
    third.provider_version = "3.6.59".to_owned();
    third.provider_generation_digest = "sha256:third".to_owned();
    assert!(tx.send(StoreWrite::ReloadProvider(Box::new(third))));
    let (ack2, rx2) = acks.allocate();
    assert!(tx.send(StoreWrite::RollbackProvider {
        meta: Box::new(initial),
        expected_target_version: "3.6.58".to_owned(),
        expected_target_digest: "sha256:new".to_owned(),
        ack_id: Some(ack2),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx2)
            .await
            .unwrap()
            .unwrap(),
        Ok(false)
    );
    let loaded2 = store.load_all().await.unwrap();
    let row2 = loaded2
        .iter()
        .find(|r| r.meta.id == "sess-rollback-fifo")
        .unwrap();
    assert_eq!(row2.meta.provider_version, "3.6.59");
    assert_eq!(row2.meta.provider_generation_digest, "sha256:third");

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.unwrap();
}

#[tokio::test]
async fn store_writer_reload_provider_with_rollback_commits_pin_and_setting_atomically() {
    // R2-H7: target pin and pre-reload rollback intent commit in ONE
    // acknowledged transaction, and a login-generation conflict rolls back BOTH.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let store = Store::connect(
        &format!("sqlite://{}?mode=rwc", db.display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let account: crate::provider_account::ProviderAccountId =
        "354e04a2-2a48-8d7c-b153-a5d18aa6725c".parse().unwrap();
    let mut initial = test_session_meta("sess-atomic-reload");
    initial.provider = "codex".to_owned();
    initial.provider_version = "3.6.56".to_owned();
    initial.provider_generation_digest = "sha256:old".to_owned();
    initial.provider_account_id = account;
    initial.provider_auth_generation = Some(2);
    store.insert_session(&initial).await.unwrap();

    let health = std::sync::Arc::new(PersistenceHealth::default());
    let (tx, rx) = StoreSink::channel(32, std::sync::Arc::clone(&health));
    let acks = crate::core::StoreAckSink::default();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let writer = tokio::spawn(run_store_writer_with_acks(
        store.clone(),
        rx,
        std::sync::Arc::clone(&health),
        shutdown_rx,
        Some(acks.clone()),
    ));

    let rollback_key = format!(
        "{}sess-atomic-reload",
        crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX
    );
    let rollback_val = serde_json::json!({
        "version": "3.6.56",
        "digest": "sha256:old",
        "target_version": "3.6.58",
        "target_digest": "sha256:new",
        "phase": "before_stop_attempt"
    });

    // Wrong login generation MUST fail and persist NEITHER sessions NOR settings.
    let mut wrong_gen = initial.clone();
    wrong_gen.provider_version = "3.6.58".to_owned();
    wrong_gen.provider_generation_digest = "sha256:new".to_owned();
    wrong_gen.provider_auth_generation = Some(99);
    let (ack_bad, rx_bad) = acks.allocate();
    assert!(tx.send(StoreWrite::ReloadProviderWithRollback {
        meta: Box::new(wrong_gen),
        rollback_key: rollback_key.clone(),
        rollback_value: rollback_val.clone(),
        ack_id: Some(ack_bad),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx_bad)
            .await
            .unwrap()
            .unwrap(),
        Ok(false)
    );
    assert_eq!(
        store
            .session_provider_release("sess-atomic-reload")
            .await
            .unwrap(),
        Some(("3.6.56".to_owned(), "sha256:old".to_owned(), Some(2)))
    );
    assert!(
        !store
            .load_settings()
            .await
            .unwrap()
            .iter()
            .any(|(k, _)| k == &rollback_key)
    );

    // Matching login generation commits BOTH atomically and resolves Ok(true).
    let mut good = initial.clone();
    good.provider_version = "3.6.58".to_owned();
    good.provider_generation_digest = "sha256:new".to_owned();
    let (ack_ok, rx_ok) = acks.allocate();
    assert!(tx.send(StoreWrite::ReloadProviderWithRollback {
        meta: Box::new(good),
        rollback_key: rollback_key.clone(),
        rollback_value: rollback_val.clone(),
        ack_id: Some(ack_ok),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx_ok)
            .await
            .unwrap()
            .unwrap(),
        Ok(true)
    );
    assert_eq!(
        store
            .session_provider_release("sess-atomic-reload")
            .await
            .unwrap(),
        Some(("3.6.58".to_owned(), "sha256:new".to_owned(), Some(2)))
    );
    assert_eq!(
        store
            .load_settings()
            .await
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == &rollback_key)
            .map(|(_, v)| v),
        Some(rollback_val)
    );

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.unwrap();
}

#[tokio::test]
async fn store_writer_mark_reload_stop_attempted_enforces_cas_on_operation_id_and_target() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let store = Store::connect(
        &format!("sqlite://{}?mode=rwc", db.display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let mut initial = test_session_meta("sess-cas-stop");
    initial.provider = "codex".to_owned();
    initial.provider_version = "3.6.56".to_owned();
    initial.provider_generation_digest = "sha256:old".to_owned();
    initial.provider_auth_generation = Some(2);
    store.insert_session(&initial).await.unwrap();

    let health = std::sync::Arc::new(PersistenceHealth::default());
    let (tx, rx) = StoreSink::channel(32, std::sync::Arc::clone(&health));
    let acks = crate::core::StoreAckSink::default();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let writer = tokio::spawn(run_store_writer_with_acks(
        store.clone(),
        rx,
        std::sync::Arc::clone(&health),
        shutdown_rx,
        Some(acks.clone()),
    ));

    let rollback_key = format!(
        "{}sess-cas-stop",
        crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX
    );
    let initial_val = serde_json::json!({
        "operation_id": "op-123",
        "version": "3.6.56",
        "digest": "sha256:old",
        "target_version": "3.6.58",
        "target_digest": "sha256:new",
        "phase": "before_stop_attempt"
    });
    let mut target_meta = initial.clone();
    target_meta.provider_version = "3.6.58".to_owned();
    target_meta.provider_generation_digest = "sha256:new".to_owned();
    let (ack_commit, rx_commit) = acks.allocate();
    assert!(tx.send(StoreWrite::ReloadProviderWithRollback {
        meta: Box::new(target_meta),
        rollback_key: rollback_key.clone(),
        rollback_value: initial_val,
        ack_id: Some(ack_commit),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx_commit)
            .await
            .unwrap()
            .unwrap(),
        Ok(true)
    );

    let stop_val = serde_json::json!({
        "operation_id": "op-123",
        "version": "3.6.56",
        "digest": "sha256:old",
        "target_version": "3.6.58",
        "target_digest": "sha256:new",
        "phase": "stop_attempted",
        "stop_command_id": "reset-77"
    });

    // Wrong operation_id MUST fail closed with Ok(false).
    let (ack_wrong_op, rx_wrong_op) = acks.allocate();
    assert!(tx.send(StoreWrite::MarkReloadStopAttempted {
        session_id: "sess-cas-stop".to_owned(),
        rollback_key: rollback_key.clone(),
        expected_operation_id: "op-stale".to_owned(),
        expected_target_version: "3.6.58".to_owned(),
        expected_target_digest: "sha256:new".to_owned(),
        rollback_value: stop_val.clone(),
        ack_id: Some(ack_wrong_op),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx_wrong_op)
            .await
            .unwrap()
            .unwrap(),
        Ok(false)
    );

    // Wrong target pin MUST fail closed with Ok(false).
    let (ack_wrong_pin, rx_wrong_pin) = acks.allocate();
    assert!(tx.send(StoreWrite::MarkReloadStopAttempted {
        session_id: "sess-cas-stop".to_owned(),
        rollback_key: rollback_key.clone(),
        expected_operation_id: "op-123".to_owned(),
        expected_target_version: "3.6.99".to_owned(),
        expected_target_digest: "sha256:other".to_owned(),
        rollback_value: stop_val.clone(),
        ack_id: Some(ack_wrong_pin),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx_wrong_pin)
            .await
            .unwrap()
            .unwrap(),
        Ok(false)
    );

    // Exact match commits atomically and returns Ok(true).
    let (ack_ok, rx_ok) = acks.allocate();
    assert!(tx.send(StoreWrite::MarkReloadStopAttempted {
        session_id: "sess-cas-stop".to_owned(),
        rollback_key: rollback_key.clone(),
        expected_operation_id: "op-123".to_owned(),
        expected_target_version: "3.6.58".to_owned(),
        expected_target_digest: "sha256:new".to_owned(),
        rollback_value: stop_val.clone(),
        ack_id: Some(ack_ok),
    }));
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(5), rx_ok)
            .await
            .unwrap()
            .unwrap(),
        Ok(true)
    );
    let stored = store
        .load_settings()
        .await
        .unwrap()
        .into_iter()
        .find(|(k, _)| k == &rollback_key)
        .map(|(_, v)| v);
    assert_eq!(stored, Some(stop_val));

    let _ = shutdown_tx.send(true);
    drop(tx);
    writer.await.unwrap();
}

async fn scoped_writer_handler_contract(url: Option<&str>) {
    use crate::core::{Hub, QueuedMessage, StoreAckSink, StoreSink};
    use std::time::Duration;
    let health = Arc::new(PersistenceHealth::default());
    let (sink, rx) = StoreSink::channel(128, health.clone());
    let hub = Hub::with_store(Some(sink.clone()));
    let fixture =
        crate::server::peer_notices::tests::document_fixture_with_hub_url(hub.clone(), url).await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let owner = crate::server::capability_exposure::test_support::OWNER_ID;
    for id in ["blocked-a", "healthy-b"] {
        let mut meta = crate::store::fixtures::session(id);
        meta.status = Status::Exited;
        meta.owner_user_id = Some(owner.to_owned());
        store.insert_session(&meta).await.unwrap();
    }
    let row = QueuedMessage {
        id: "q-fixture-b".into(),
        text: "withdraw".into(),
        content: vec![],
        cmid: Some("widget-fixture-b".into()),
        schedule: None,
        origin: None,
        initiator: None,
        explicit: None,
    };
    store
        .update_pending("healthy-b", &[row], &[])
        .await
        .unwrap();
    crate::server::restore_hub_from_store(store, &hub)
        .await
        .unwrap();
    if url.is_some() {
        store.execute_for_test("CREATE FUNCTION fixture_fail_a_event() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.session_id = 'blocked-a' THEN RAISE EXCEPTION 'fixture local failure' USING ERRCODE = '40001'; END IF; RETURN NEW; END; $$").await.unwrap();
        store.execute_for_test("CREATE TRIGGER fixture_fail_a_event BEFORE INSERT ON events FOR EACH ROW EXECUTE FUNCTION fixture_fail_a_event()").await.unwrap();
    } else {
        store.execute_for_test("CREATE TRIGGER fixture_fail_a_event BEFORE INSERT ON events WHEN NEW.session_id = 'blocked-a' BEGIN SELECT RAISE(ABORT, 'fixture local failure'); END").await.unwrap();
    }
    let acks: StoreAckSink = hub.store_ack_sink();
    let (shutdown_tx, shutdown) = tokio::sync::watch::channel(false);
    let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
        store.clone(),
        rx,
        health,
        shutdown,
        Some(acks.clone()),
    ));
    for id in ["blocked-a", "healthy-b"] {
        assert!(sink.send(StoreWrite::AppendEvent(Envelope {
            session_id: id.into(),
            seq: 1,
            cmid: None,
            event: Event::Lifecycle {
                status: Status::Exited,
                detail: None
            },
        })));
    }
    let principal = ProductPrincipal {
        user_id: owner.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let caller = crate::prompt_origin::RequestCaller::Person;
    let command =
        serde_json::json!({"type":"remove_queued","session_id":"healthy-b","id":"q-fixture-b"})
            .to_string();
    // Widget-CMID withdrawal uses the existing acknowledged pending commit
    // in the real WS production handler, not a synthetic success result.
    assert!(
        tokio::time::timeout(
            Duration::from_secs(15),
            crate::server::client_ws::handle_command(
                state,
                &principal,
                &caller,
                &command,
                &mut Default::default(),
                None
            )
        )
        .await
        .unwrap()
    );
    assert!(
        hub.queue_and_drafts("healthy-b", |_| true)
            .unwrap()
            .0
            .is_empty()
    );
    let loaded = store.load_all().await.unwrap();
    let b = loaded.iter().find(|s| s.meta.id == "healthy-b").unwrap();
    assert!(b.queue.is_empty());
    assert_eq!(b.events.len(), 1);
    let a = loaded.iter().find(|s| s.meta.id == "blocked-a").unwrap();
    assert!(a.events.is_empty(), "A still failing when B accepted");

    // A real cross-session order write is a global dependency: a later
    // scoped ACK cannot pass it while A's prior write is unresolved.
    assert!(sink.send(StoreWrite::UpdateSessionOrder {
        order: vec!["healthy-b".into(), "blocked-a".into()],
    }));
    let (dependent_id, dependent_rx) = acks.allocate();
    assert!(sink.send(StoreWrite::UpdatePending {
        session_id: "healthy-b".into(),
        queue: vec![],
        drafts: vec![],
        settled_notices: vec![],
        released_claims: vec![],
        retired_dispatches: vec![],
        require_claim_release: false,
        ack_id: Some(dependent_id),
        consumed_wakeup: None,
        ticket: None,
    }));
    assert!(
        tokio::time::timeout(Duration::from_secs(10), dependent_rx)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    let (barrier_id, barrier_rx) = acks.allocate();
    assert!(sink.send(StoreWrite::Barrier {
        session_id: None,
        beside_ledger: false,
        ack_id: Some(barrier_id)
    }));
    assert!(
        tokio::time::timeout(Duration::from_secs(10), barrier_rx)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    if url.is_some() {
        store
            .execute_for_test("DROP TRIGGER fixture_fail_a_event ON events")
            .await
            .unwrap();
    } else {
        store
            .execute_for_test("DROP TRIGGER fixture_fail_a_event")
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (id, result) = acks.allocate();
            assert!(sink.send(StoreWrite::Barrier {
                session_id: None,
                beside_ledger: false,
                ack_id: Some(id)
            }));
            if result.await.unwrap().is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    let restored = store.load_all().await.unwrap();
    assert_eq!(
        restored
            .iter()
            .find(|s| s.meta.id == "blocked-a")
            .unwrap()
            .events
            .len(),
        1
    );
    assert_eq!(
        restored
            .iter()
            .find(|s| s.meta.id == "healthy-b")
            .unwrap()
            .events
            .len(),
        1
    );
    shutdown_tx.send(true).unwrap();
    writer.await.unwrap();
}

#[tokio::test]
async fn sqlite_scoped_writer_durable_handler_progress_during_local_failure() {
    scoped_writer_handler_contract(None).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns isolated database)"]
async fn postgres_scoped_writer_durable_handler_progress_during_local_failure() {
    scoped_writer_handler_contract(Some(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap())).await;
}
