//! Conformance tests for Stage 4 Target-hosted `run_workflow` persistence
//! across SQLite and PostgreSQL.

#![allow(clippy::too_many_lines)]

use serde_json::json;

use super::*;
use crate::agent_model::{Event, NoticeKind, is_reserved_call_notice_cmid, is_tracked_notice_cmid};
use crate::model::{Envelope, SessionMeta};
use crate::prompt_origin::origin_from_cmid;
use crate::store::{DispatchClaim, NoticeDeliveryState, Store};

async fn open_sqlite_store() -> Store {
    let root = std::env::temp_dir().join(format!("cowboy-workflow-store-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let db = root.join("wf.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, root.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

async fn insert_session(store: &Store, id: &str) {
    let meta: SessionMeta = serde_json::from_value(json!({
        "id": id,
        "provider": "antigravity",
        "machine_id": "hawk",
        "cwd": "/tmp/work",
        "title": "workflow-test",
        "origin": "api",
        "status": "running"
    }))
    .unwrap();
    store.insert_session(&meta).await.unwrap();
}

fn admit_wf_req(
    wf_id: &str,
    parent: &str,
    target: &str,
    op: &str,
    sync_wait: Option<(&str, i64)>,
) -> AdmitWorkflow {
    AdmitWorkflow {
        workflow_id: wf_id.to_owned(),
        run_incarnation: format!("inc-{wf_id}"),
        parent_session_id: parent.to_owned(),
        owner_user_id: String::new(),
        provider_account_id: String::new(),
        runtime_machine_id: "ovh".to_owned(),
        target_machine_id: target.to_owned(),
        operation_id: op.to_owned(),
        args_hash: format!("hash-{op}"),
        description: "Test workflow".to_owned(),
        cwd: "/tmp/work".to_owned(),
        script_path: None,
        admitted_mode_rev: 1,
        parent_cutoff_seq: 10,
        trajectory_snapshot_json: "[]".to_owned(),
        definitions_json: "{}".to_owned(),
        sync_wait_reserved: sync_wait.is_some(),
        sync_wait_owner: sync_wait.map(|(owner, _)| owner.to_owned()),
        sync_wait_lease_until_ms: sync_wait.map(|(_, lease)| lease),
        deadline_ms: 2_000_000,
        now_ms: 1_000_000,
    }
}

async fn run_workflow_lifecycle_suite(store: &Store, suffix: &str) {
    let cmid = completion_id_for_workflow("wf-1");
    assert_eq!(NoticeKind::from_cmid(&cmid), Some(NoticeKind::Workflow));
    assert!(is_tracked_notice_cmid(&cmid));
    assert!(is_reserved_call_notice_cmid(&cmid));
    assert_eq!(
        origin_from_cmid(Some(&cmid)),
        crate::prompt_origin::PromptOrigin::cowboy("workflow")
    );

    let parent = format!("parent-wf-{suffix}");
    let target = format!("hawk-{suffix}");
    insert_session(store, &parent).await;

    let wf1_id = format!("wf-1-{suffix}");
    let out1 = store
        .admit_workflow(admit_wf_req(
            &wf1_id,
            &parent,
            &target,
            "op-1",
            Some(("boot-a", 1_015_000)),
        ))
        .await
        .unwrap();
    let wf1 = match out1 {
        AdmitWorkflowOutcome::Admitted(w) => *w,
        other => panic!("expected admitted, got {other:?}"),
    };
    assert_eq!(wf1.state, WorkflowState::Starting);
    assert!(wf1.sync_wait_reserved);

    // Idempotent replay with same args_hash; conflict with different args_hash.
    let replay = store
        .admit_workflow(admit_wf_req(&wf1_id, &parent, &target, "op-1", None))
        .await
        .unwrap();
    assert!(matches!(replay, AdmitWorkflowOutcome::IdempotentReplay(_)));

    let mut conflict_req = admit_wf_req(&wf1_id, &parent, &target, "op-1", None);
    conflict_req.args_hash = "different-hash".to_owned();
    assert_eq!(
        store.admit_workflow(conflict_req).await.unwrap(),
        AdmitWorkflowOutcome::OperationConflict
    );

    // Session concurrency cap = 2.
    let wf2_id = format!("wf-2-{suffix}");
    assert!(matches!(
        store
            .admit_workflow(admit_wf_req(&wf2_id, &parent, &target, "op-2", None))
            .await
            .unwrap(),
        AdmitWorkflowOutcome::Admitted(_)
    ));
    let wf3_id = format!("wf-3-{suffix}");
    assert_eq!(
        store
            .admit_workflow(admit_wf_req(&wf3_id, &parent, &target, "op-3", None))
            .await
            .unwrap(),
        AdmitWorkflowOutcome::SessionConcurrencyLimit
    );

    // Transition to running + idempotent phase/log events.
    let running = store
        .mark_workflow_running(&wf1_id, &wf1.run_incarnation, 1_000_100)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(running.state, WorkflowState::Running);

    let ev1 = store
        .record_workflow_event(RecordWorkflowEvent {
            workflow_id: wf1_id.clone(),
            rpc_id: "rpc-phase-1".to_owned(),
            args_hash: "h-phase-1".to_owned(),
            kind: WorkflowEventKind::Phase,
            phase_name: Some("scan".to_owned()),
            body: "scan".to_owned(),
            now_ms: 1_000_200,
        })
        .await
        .unwrap();
    assert!(matches!(ev1, RecordWorkflowEventOutcome::Recorded(ref e) if e.seq == 1));
    let ev1_replay = store
        .record_workflow_event(RecordWorkflowEvent {
            workflow_id: wf1_id.clone(),
            rpc_id: "rpc-phase-1".to_owned(),
            args_hash: "h-phase-1".to_owned(),
            kind: WorkflowEventKind::Phase,
            phase_name: Some("scan".to_owned()),
            body: "scan".to_owned(),
            now_ms: 1_000_201,
        })
        .await
        .unwrap();
    assert!(matches!(ev1_replay, RecordWorkflowEventOutcome::Replay(_)));

    // Settle terminal while sync_wait lease is active -> pending_sync notice.
    let settled = store
        .settle_workflow_terminal(SettleWorkflowTerminal {
            workflow_id: wf1_id.clone(),
            terminal_state: WorkflowState::Completed,
            exit_code: Some(0),
            error_line: None,
            error_message: None,
            output_tail: "42".to_owned(),
            output_total_bytes: 2,
            output_truncated: false,
            target_cleanup_confirmed: true,
            notice_text: "[Cowboy] workflow completed".to_owned(),
            current_boot_id: "boot-a".to_owned(),
            suppress_notice: false,
            now_ms: 1_001_000,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.workflow.state, WorkflowState::Completed);
    assert_eq!(
        settled.workflow.cleanup_state,
        WorkflowCleanupState::Confirmed
    );
    let notice = settled.notice.unwrap();
    assert_eq!(notice.state, NoticeDeliveryState::PendingSync);

    // Wrong boot_id cannot consume; right boot_id consumes strictly once.
    assert!(
        store
            .try_consume_sync_wait_notice(
                &wf1_id,
                "boot-other",
                r#"{"state":"completed"}"#,
                1_001_100
            )
            .await
            .unwrap()
            .is_none()
    );
    let consumed_wf = store
        .try_consume_sync_wait_notice(&wf1_id, "boot-a", r#"{"state":"completed"}"#, 1_001_200)
        .await
        .unwrap()
        .unwrap();
    assert!(!consumed_wf.sync_wait_reserved);
    assert_eq!(
        consumed_wf.handoff_state,
        WorkflowHandoffState::SyncReturned
    );
    assert_eq!(
        consumed_wf.handoff_payload_json.as_deref(),
        Some(r#"{"state":"completed"}"#)
    );
    // Second consumption must return None (exact rows_affected == 1 CAS).
    assert!(
        store
            .try_consume_sync_wait_notice(&wf1_id, "boot-a", r#"{"state":"completed"}"#, 1_001_300)
            .await
            .unwrap()
            .is_none()
    );
    let notice_after = store
        .workflow_notice(&parent, &completion_id_for_workflow(&wf1_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice_after.state, NoticeDeliveryState::Consumed);
    assert_eq!(
        notice_after.reason.as_deref(),
        Some("returned_synchronously")
    );

    // Orphaned pending_sync promotion across Controller restart (boot mismatch).
    let wf4_id = format!("wf-4-{suffix}");
    assert!(matches!(
        store
            .admit_workflow(admit_wf_req(
                &wf4_id,
                &parent,
                &target,
                "op-4",
                Some(("boot-old", 1_050_000)),
            ))
            .await
            .unwrap(),
        AdmitWorkflowOutcome::Admitted(_)
    ));
    store
        .settle_workflow_terminal(SettleWorkflowTerminal {
            workflow_id: wf4_id.clone(),
            terminal_state: WorkflowState::Completed,
            exit_code: Some(0),
            error_line: None,
            error_message: None,
            output_tail: "ok".to_owned(),
            output_total_bytes: 2,
            output_truncated: false,
            target_cleanup_confirmed: true,
            notice_text: "[Cowboy] wf4 done".to_owned(),
            current_boot_id: "boot-old".to_owned(),
            suppress_notice: false,
            now_ms: 1_002_000,
        })
        .await
        .unwrap()
        .unwrap();
    let promoted = store
        .promote_orphaned_pending_sync_notices("boot-new", 1_002_500)
        .await
        .unwrap();
    assert!(
        promoted
            .iter()
            .any(|n| n.workflow_id == wf4_id && n.state == NoticeDeliveryState::Enqueued)
    );

    // Notice delivery claim + transcript echo -> accepted -> TurnEnd -> consumed.
    let wf4_cmid = completion_id_for_workflow(&wf4_id);
    let claim = store
        .begin_call_notice_dispatch(&parent, &wf4_cmid, "cmd-wf4", 1_003_000)
        .await
        .unwrap();
    assert!(matches!(claim, DispatchClaim::Claimed(_)));
    let echo = Envelope {
        session_id: parent.clone(),
        seq: 1,
        cmid: Some(wf4_cmid.clone()),
        event: Event::Update {
            update: json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "done"}}),
        },
    };
    let turn_end = Envelope {
        session_id: parent.clone(),
        seq: 2,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "EndTurn".to_owned(),
            usage: None,
        },
    };
    let hw = std::collections::HashMap::from([(parent.clone(), 2u64)]);
    store
        .upsert_event_batch(&[echo, turn_end], &hw)
        .await
        .unwrap();
    let n_done = store
        .workflow_notice(&parent, &wf4_cmid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n_done.state, NoticeDeliveryState::Consumed);
    assert_eq!(n_done.reason.as_deref(), Some("turn_completed"));
}

async fn run_workflow_agent_and_cancel_suite(store: &Store, suffix: &str) {
    let parent = format!("parent-ag-{suffix}");
    let target = format!("hawk-ag-{suffix}");
    let wf_id = format!("wf-ag-{suffix}");
    insert_session(store, &parent).await;
    let wf = match store
        .admit_workflow(admit_wf_req(&wf_id, &parent, &target, "op-ag", None))
        .await
        .unwrap()
    {
        AdmitWorkflowOutcome::Admitted(w) => *w,
        other => panic!("expected admitted, got {other:?}"),
    };
    store
        .mark_workflow_running(&wf_id, &wf.run_incarnation, 1_000_100)
        .await
        .unwrap()
        .unwrap();

    // CancelRpc before arrival writes cancel_tombstone; subsequent reserve returns Cancelled
    // regardless of args_hash.
    let early_cancel = store
        .cancel_workflow_rpc(&wf_id, "rpc-early", 1_000_150)
        .await
        .unwrap();
    assert!(early_cancel.cancelled);
    assert_eq!(
        store
            .check_or_reserve_workflow_rpc(
                &wf_id,
                "rpc-early",
                WorkflowRpcKind::AgentRun,
                "any-hash",
                1_000_160
            )
            .await
            .unwrap(),
        RpcReserveOutcome::Cancelled
    );

    // Multi-turn child agent: reserve -> admit -> dispatch -> Finish -> TurnEnd -> waiting.
    assert_eq!(
        store
            .check_or_reserve_workflow_rpc(
                &wf_id,
                "rpc-run-1",
                WorkflowRpcKind::AgentRun,
                "h-run-1",
                1_000_200
            )
            .await
            .unwrap(),
        RpcReserveOutcome::Reserved
    );
    let child_sess = format!("sess-wf-child-{suffix}");
    insert_session(store, &child_sess).await;
    let agent_id = format!("wfa-1-{suffix}");
    let admitted = store
        .admit_workflow_agent_run(AdmitWorkflowAgentRun {
            agent_id: agent_id.clone(),
            workflow_id: wf_id.clone(),
            parent_session_id: parent.clone(),
            session_id: child_sess.clone(),
            owner_user_id: String::new(),
            provider_account_id: String::new(),
            runtime_machine_id: format!("ovh-ag-{suffix}"),
            target_machine_id: target.clone(),
            create_rpc_id: "rpc-create-1".to_owned(),
            rpc_id: "rpc-run-1".to_owned(),
            phase_name: Some("analyze".to_owned()),
            role: Some("Analyst".to_owned()),
            type_name: "self".to_owned(),
            workspace_mode: WorkflowAgentWorkspaceMode::Share,
            workspace_path: "/tmp/wt".to_owned(),
            branch_name: Some("cowboy/wf-branch".to_owned()),
            model: "gemini-4-hydrogen".to_owned(),
            enable_write_tools: true,
            enable_mcp_tools: false,
            system_prompt: None,
            single_shot: false,
            turn_token: "tok-1".to_owned(),
            schema_json: Some(r#"{"type":"object"}"#.to_owned()),
            now_ms: 1_000_210,
        })
        .await
        .unwrap();
    let agent = match admitted {
        AdmitWorkflowAgentOutcome::Admitted(a) => *a,
        other => panic!("expected admitted agent, got {other:?}"),
    };
    assert_eq!(agent.active_turn_seq, 1);

    store
        .mark_workflow_agent_running(&agent_id, 1, None, None, 1_000_220)
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .record_workflow_agent_dispatch(
                (&agent_id, &agent.session_id),
                1,
                "cmd-1",
                Some("ep-1"),
                Some(41),
                1_000_230,
            )
            .await
            .unwrap()
    );
    let floor = store
        .workflow_agent_by_id(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(floor.active_dispatch_floor_seq, 41);

    let valid_sha = "0123456789abcdef0123456789abcdef01234567".to_owned();
    // Wrong token, missing worker_epoch, or short SHA rejected; valid Finish accepted once; second returns AlreadyFinished.
    assert_eq!(
        store
            .record_workflow_agent_finish(RecordWorkflowAgentFinish {
                agent_id: agent_id.clone(),
                turn_seq: 1,
                turn_token: "wrong-tok".to_owned(),
                worker_epoch: Some("ep-1".to_owned()),
                finish_json: r#"{"ok":true}"#.to_owned(),
                head_commit: Some(valid_sha.clone()),
                now_ms: 1_000_240,
            })
            .await
            .unwrap(),
        RecordWorkflowAgentFinishOutcome::InvalidTurnOrToken
    );
    assert_eq!(
        store
            .record_workflow_agent_finish(RecordWorkflowAgentFinish {
                agent_id: agent_id.clone(),
                turn_seq: 1,
                turn_token: "tok-1".to_owned(),
                worker_epoch: None,
                finish_json: r#"{"ok":true}"#.to_owned(),
                head_commit: Some(valid_sha.clone()),
                now_ms: 1_000_245,
            })
            .await
            .unwrap(),
        RecordWorkflowAgentFinishOutcome::InvalidTurnOrToken
    );
    assert!(matches!(
        store
            .record_workflow_agent_finish(RecordWorkflowAgentFinish {
                agent_id: agent_id.clone(),
                turn_seq: 1,
                turn_token: "tok-1".to_owned(),
                worker_epoch: Some("ep-1".to_owned()),
                finish_json: r#"{"ok":true}"#.to_owned(),
                head_commit: Some(valid_sha.clone()),
                now_ms: 1_000_250,
            })
            .await
            .unwrap(),
        RecordWorkflowAgentFinishOutcome::Recorded(_)
    ));
    assert_eq!(
        store
            .record_workflow_agent_finish(RecordWorkflowAgentFinish {
                agent_id: agent_id.clone(),
                turn_seq: 1,
                turn_token: "tok-1".to_owned(),
                worker_epoch: Some("ep-1".to_owned()),
                finish_json: r#"{"ok":false}"#.to_owned(),
                head_commit: Some(valid_sha),
                now_ms: 1_000_260,
            })
            .await
            .unwrap(),
        RecordWorkflowAgentFinishOutcome::AlreadyFinished
    );

    let settled_t1 = store
        .settle_workflow_agent_turn_end(SettleWorkflowAgentTurnEnd {
            agent_id: agent_id.clone(),
            expected_turn_seq: 1,
            turn_completed: true,
            fallback_text: None,
            error_message: None,
            now_ms: 1_000_300,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled_t1.agent.state, WorkflowAgentState::Waiting);
    assert_eq!(settled_t1.receipt_state, WorkflowRpcState::Completed);
    let parsed: serde_json::Value =
        serde_json::from_str(settled_t1.response_json.as_deref().unwrap()).unwrap();
    assert_eq!(parsed["result"], json!({"ok": true}));
    assert_eq!(
        parsed["head_commit"],
        json!("0123456789abcdef0123456789abcdef01234567")
    );

    // Turn 2 on multi-turn handle -> CancelRpc sets cancel_requested_turn_seq (handle stays usable!).
    assert_eq!(
        store
            .check_or_reserve_workflow_rpc(
                &wf_id,
                "rpc-turn-2",
                WorkflowRpcKind::AgentTurn,
                "h-turn-2",
                1_000_400
            )
            .await
            .unwrap(),
        RpcReserveOutcome::Reserved
    );
    let turn2 = store
        .admit_workflow_agent_turn(AdmitWorkflowAgentTurn {
            workflow_id: wf_id.clone(),
            agent_id: agent_id.clone(),
            rpc_id: "rpc-turn-2".to_owned(),
            owner_user_id: String::new(),
            provider_account_id: String::new(),
            runtime_machine_id: format!("ovh-ag-{suffix}"),
            turn_token: "tok-2".to_owned(),
            schema_json: None,
            now_ms: 1_000_410,
        })
        .await
        .unwrap();
    assert!(matches!(turn2, AdmitWorkflowAgentOutcome::Admitted(ref a) if a.active_turn_seq == 2));

    let cancel_t2 = store
        .cancel_workflow_rpc(&wf_id, "rpc-turn-2", 1_000_420)
        .await
        .unwrap();
    assert!(cancel_t2.cancelled);
    assert_eq!(
        cancel_t2.affected_agent.unwrap().cancel_requested_turn_seq,
        Some(2)
    );
    let settled_t2 = store
        .settle_workflow_agent_turn_end(SettleWorkflowAgentTurnEnd {
            agent_id: agent_id.clone(),
            expected_turn_seq: 2,
            turn_completed: true,
            fallback_text: Some("late text".to_owned()),
            error_message: None,
            now_ms: 1_000_430,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled_t2.receipt_state, WorkflowRpcState::Cancelled);
    assert_eq!(settled_t2.agent.state, WorkflowAgentState::Waiting);

    // Close agent -> stopping -> 3-flag independent cleanup -> killed + workflow confirmed.
    let close_out = store
        .request_workflow_agent_close(&wf_id, &agent_id, "rpc-close-1", "h-close-1", 1_000_500)
        .await
        .unwrap();
    assert!(
        matches!(close_out, WorkflowAgentCloseOutcome::Closed(ref a) if a.state == WorkflowAgentState::Stopping)
    );

    // Settle workflow terminal with target_cleanup_confirmed=true -> still unconfirmed until agent confirms!
    let wf_done = store
        .settle_workflow_terminal(SettleWorkflowTerminal {
            workflow_id: wf_id.clone(),
            terminal_state: WorkflowState::Completed,
            exit_code: Some(0),
            error_line: None,
            error_message: None,
            output_tail: "done".to_owned(),
            output_total_bytes: 4,
            output_truncated: false,
            target_cleanup_confirmed: true,
            notice_text: "[Cowboy] done".to_owned(),
            current_boot_id: "boot-x".to_owned(),
            suppress_notice: false,
            now_ms: 1_000_600,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        wf_done.workflow.cleanup_state,
        WorkflowCleanupState::Unconfirmed
    );

    let step1 = store
        .update_workflow_agent_cleanup_flags(&agent_id, true, false, false, None, 1_000_610)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(step1.agent.cleanup_state, WorkflowCleanupState::Unconfirmed);
    assert!(!step1.workflow_confirmed);

    let step2 = store
        .update_workflow_agent_cleanup_flags(&agent_id, false, true, true, None, 1_000_620)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(step2.agent.state, WorkflowAgentState::Killed);
    assert_eq!(step2.agent.cleanup_state, WorkflowCleanupState::Confirmed);
    assert!(step2.workflow_confirmed);

    let wf_final = store.get_workflow_by_id(&wf_id).await.unwrap().unwrap();
    assert_eq!(wf_final.cleanup_state, WorkflowCleanupState::Confirmed);
}

#[tokio::test]
async fn sqlite_workflows_lifecycle_and_agents() {
    let store = open_sqlite_store().await;
    run_workflow_lifecycle_suite(&store, "sqlite").await;
    run_workflow_agent_and_cancel_suite(&store, "sqlite").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_workflows_lifecycle_and_agents() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL")
        .expect("COWBOY_TEST_POSTGRES_URL must be set for postgres tests");
    let root = std::env::temp_dir().join(format!("cowboy-workflow-pg-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::connect(&url, root.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    let suffix = format!("pg-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    run_workflow_lifecycle_suite(&store, &suffix).await;
    run_workflow_agent_and_cancel_suite(&store, &suffix).await;
}
