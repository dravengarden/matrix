//! Conformance tests for `subagent_sessions`,
//! `subagent_turns`, and `subagent_notices` across SQLite and PostgreSQL.

use std::collections::HashMap;

use serde_json::json;

use super::*;
use crate::agent_model::{Event, NoticeKind, is_reserved_call_notice_cmid, is_tracked_notice_cmid};
use crate::model::{Envelope, SessionMeta};
use crate::prompt_origin::origin_from_cmid;
use crate::store::child_capacity::MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE;
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use crate::store::{DispatchClaim, NoticeDeliveryState, NoticeEchoEvidence, Store};

async fn open_store(url: &str) -> Store {
    let root = std::env::temp_dir().join(format!("cowboy-subagent-store-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::connect(url, root.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

async fn insert_session(store: &Store, id: &str) {
    let meta: SessionMeta = serde_json::from_value(json!({
        "id": id,
        "provider": "antigravity",
        "machine_id": "hawk",
        "cwd": "/tmp/work",
        "title": "subagent-test",
        "origin": "api",
        "status": "running"
    }))
    .unwrap();
    store.insert_session(&meta).await.unwrap();
}

fn start_req(
    sub_id: &str,
    parent: &str,
    child: &str,
    op: &str,
    machine: &str,
) -> AdmitSubagentStart {
    AdmitSubagentStart {
        subagent_id: sub_id.to_owned(),
        parent_session_id: parent.to_owned(),
        child_session_id: child.to_owned(),
        operation_id: op.to_owned(),
        args_hash: format!("hash-{op}"),
        owner_user_id: "owner-1".to_owned(),
        provider_account_id: String::new(),
        runtime_machine_id: machine.to_owned(),
        target_machine_id: "hawk".to_owned(),
        type_name: "research".to_owned(),
        role: "Inspector\0nul".to_owned(),
        workspace_mode: SubagentWorkspaceMode::Share,
        model: None,
        enable_write_tools: false,
        enable_mcp_tools: false,
        prompt_preview: "Inspect\0repo".to_owned(),
        clear_generation: 0,
        now_ms: 1_000_000,
    }
}

async fn run_clear_tests(store: &Store, suffix: &str) {
    let parent = format!("parent-def-{suffix}");
    insert_session(store, &parent).await;

    let child = format!("child-def-{suffix}");
    let sub_id = format!("sub-def-{suffix}");
    insert_session(store, &child).await;
    store
        .admit_subagent_start(start_req(&sub_id, &parent, &child, "op-clr", "ovh"))
        .await
        .unwrap();
    store
        .clear_conversation(&parent, 1_020_000, None, None, None)
        .await
        .unwrap();
    let after_clear = store
        .subagent_session(&parent, &sub_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_clear.state, SubagentState::Stopping);
}

#[allow(clippy::too_many_lines)]
async fn run_lifecycle_and_notice_tests(store: &Store, suffix: &str) {
    let parent = format!("parent-life-{suffix}");
    let child = format!("child-life-{suffix}");
    let sub_id = format!("sub-{suffix}-1");
    insert_session(store, &parent).await;
    insert_session(store, &child).await;

    let req = start_req(&sub_id, &parent, &child, "op-start-1", "ovh");
    let AdmitSubagentStartOutcome::Admitted(rec) =
        store.admit_subagent_start(req.clone()).await.unwrap()
    else {
        panic!("expected Admitted");
    };
    assert_eq!(rec.role, "Inspectornul");
    assert_eq!(rec.state, SubagentState::Starting);
    assert_eq!(rec.cleanup_state, SubagentCleanupState::Unconfirmed);

    let AdmitSubagentStartOutcome::Replayed(rep) =
        store.admit_subagent_start(req.clone()).await.unwrap()
    else {
        panic!("expected Replayed");
    };
    assert_eq!(rep.subagent_id, sub_id);

    let mut conflict = req.clone();
    conflict.args_hash = "different-hash".to_owned();
    assert_eq!(
        store.admit_subagent_start(conflict).await.unwrap(),
        AdmitSubagentStartOutcome::OperationConflict
    );

    let running = store
        .mark_subagent_running(
            &sub_id,
            1,
            Some("/work/tree-1"),
            Some("cowboy/sub-1"),
            1_000_100,
        )
        .await
        .unwrap()
        .expect("mark running");
    assert_eq!(running.state, SubagentState::Running);
    assert_eq!(running.workspace_path, "/work/tree-1");

    // Stale turn_seq CAS must not clobber.
    assert!(
        store
            .settle_subagent_turn(SettleSubagentTurn {
                subagent_id: sub_id.clone(),
                expected_turn_seq: 99,
                next_session_state: SubagentState::Idle,
                turn_state: SubagentTurnState::Completed,
                report: Some("stale".to_owned()),
                error: None,
                notice_text: Some("stale".to_owned()),
                current_parent_clear_generation: 0,
                now_ms: 1_000_200,
            })
            .await
            .unwrap()
            .is_none()
    );

    let settled = store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: sub_id.clone(),
            expected_turn_seq: 1,
            next_session_state: SubagentState::Idle,
            turn_state: SubagentTurnState::Completed,
            report: Some("Turn 1 done".to_owned()),
            error: None,
            notice_text: Some("[Cowboy] Subagent turn 1 complete".to_owned()),
            current_parent_clear_generation: 0,
            now_ms: 1_000_300,
        })
        .await
        .unwrap()
        .expect("turn 1 settled");
    assert_eq!(settled.state, SubagentState::Idle);
    assert_eq!(settled.last_report.as_deref(), Some("Turn 1 done"));

    let cid1 = completion_id_for_subagent_turn(&sub_id, 1);
    assert_eq!(NoticeKind::from_cmid(&cid1), Some(NoticeKind::Subagent));
    assert!(is_tracked_notice_cmid(&cid1));
    assert!(is_reserved_call_notice_cmid(&cid1));
    assert_eq!(origin_from_cmid(Some(&cid1)).source, "subagent");

    let notice = store
        .subagent_notice(&parent, &cid1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice.state, NoticeDeliveryState::Enqueued);

    let DispatchClaim::Claimed(_) = store
        .begin_call_notice_dispatch(&parent, &cid1, "cmd-sub-1", 1_000_350)
        .await
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    echo_parent_notice(store, &parent, &cid1, &notice.notice_text).await;

    // Multi-turn send (Turn 2) + replay + busy refusal + withdrawal by max_turn_seq.
    let turn2_req = AdmitSubagentTurn {
        parent_session_id: parent.clone(),
        subagent_id: sub_id.clone(),
        operation_id: "op-send-2".to_owned(),
        args_hash: "hash-send-2".to_owned(),
        prompt_preview: "Follow up".to_owned(),
        now_ms: 1_000_600,
    };
    let AdmitSubagentTurnOutcome::Admitted { session, turn } =
        store.admit_subagent_turn(turn2_req.clone()).await.unwrap()
    else {
        panic!("expected turn 2 Admitted");
    };
    assert_eq!(session.active_turn_seq, 2);
    assert_eq!(turn.turn_seq, 2);

    assert!(matches!(
        store.admit_subagent_turn(turn2_req).await.unwrap(),
        AdmitSubagentTurnOutcome::Replayed { .. }
    ));
    assert_eq!(
        store
            .admit_subagent_turn(AdmitSubagentTurn {
                parent_session_id: parent.clone(),
                subagent_id: sub_id.clone(),
                operation_id: "op-send-3".to_owned(),
                args_hash: "hash-send-3".to_owned(),
                prompt_preview: "Too early".to_owned(),
                now_ms: 1_000_650,
            })
            .await
            .unwrap(),
        AdmitSubagentTurnOutcome::Busy
    );

    store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: sub_id.clone(),
            expected_turn_seq: 2,
            next_session_state: SubagentState::Idle,
            turn_state: SubagentTurnState::Completed,
            report: Some("Turn 2 done".to_owned()),
            error: None,
            notice_text: Some("[Cowboy] Subagent turn 2 complete".to_owned()),
            current_parent_clear_generation: 0,
            now_ms: 1_000_700,
        })
        .await
        .unwrap()
        .expect("turn 2 settled");
    let cid2 = completion_id_for_subagent_turn(&sub_id, 2);
    assert_eq!(
        store
            .subagent_notice(&parent, &cid2)
            .await
            .unwrap()
            .unwrap()
            .state,
        NoticeDeliveryState::Enqueued
    );
}

async fn run_hard_delete_and_caps_tests(store: &Store, suffix: &str) {
    let parent = format!("parent-cap-{suffix}");
    insert_session(store, &parent).await;

    let mut sub_ids = Vec::new();
    let mut child_ids = Vec::new();
    for idx in 0..MAX_ACTIVE_TIER_B_PER_PARENT {
        let sub_id = format!("sub-cap-{suffix}-{idx}");
        let child_id = format!("child-cap-{suffix}-{idx}");
        insert_session(store, &child_id).await;
        let out = store
            .admit_subagent_start(start_req(
                &sub_id,
                &parent,
                &child_id,
                &format!("op-{idx}"),
                &format!("m-{suffix}"),
            ))
            .await
            .unwrap();
        assert!(matches!(out, AdmitSubagentStartOutcome::Admitted(_)));
        sub_ids.push(sub_id);
        child_ids.push(child_id);
    }
    let extra_child = format!("child-cap-{suffix}-extra");
    insert_session(store, &extra_child).await;
    assert_eq!(
        store
            .admit_subagent_start(start_req(
                &format!("sub-cap-{suffix}-extra"),
                &parent,
                &extra_child,
                "op-extra",
                &format!("m-{suffix}"),
            ))
            .await
            .unwrap(),
        AdmitSubagentStartOutcome::ParentActiveLimit
    );

    // Retention hard-delete must NOT purge parent OR child while subagent is unconfirmed.
    let child0 = &child_ids[0];
    store.delete_session(&parent).await.unwrap();
    store.delete_session(child0).await.unwrap();
    let _ = store.purge_deleted(-1).await.unwrap();
    assert!(
        store
            .subagent_session(&parent, &sub_ids[0])
            .await
            .unwrap()
            .is_some()
    );

    // Confirm kill for all 4 children -> now both parent and child0 purge cleanly.
    for sid in &sub_ids {
        store.confirm_subagent_killed(sid, 2_000_000).await.unwrap();
    }
    let purged = store.purge_deleted(-1).await.unwrap();
    assert!(
        purged >= 2,
        "expected parent and child0 purged, got {purged}"
    );
    assert!(
        store
            .subagent_session(&parent, &sub_ids[0])
            .await
            .unwrap()
            .is_none()
    );
}

async fn run_failed_cleanup_tests(store: &Store, suffix: &str) {
    let parent = format!("parent-fail-{suffix}");
    let child = format!("child-fail-{suffix}");
    let sub_id = format!("sub-fail-{suffix}");
    insert_session(store, &parent).await;
    insert_session(store, &child).await;

    let req = start_req(
        &sub_id,
        &parent,
        &child,
        "op-fail-1",
        &format!("mf-{suffix}"),
    );
    let AdmitSubagentStartOutcome::Admitted(_) = store.admit_subagent_start(req).await.unwrap()
    else {
        panic!("expected Admitted for failed-cleanup test");
    };
    store
        .mark_subagent_running(&sub_id, 1, Some("/work/fail"), None, 1_100_000)
        .await
        .unwrap()
        .expect("mark running");
    // Settle turn into Failed (cleanup_state stays unconfirmed).
    store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: sub_id.clone(),
            expected_turn_seq: 1,
            next_session_state: SubagentState::Failed,
            turn_state: SubagentTurnState::Failed,
            report: None,
            error: Some("child crashed".to_owned()),
            notice_text: None,
            current_parent_clear_generation: 0,
            now_ms: 1_100_100,
        })
        .await
        .unwrap()
        .expect("failed turn settled");

    assert!(
        store
            .non_terminal_or_unconfirmed_subagents()
            .await
            .unwrap()
            .iter()
            .any(|r| r.subagent_id == sub_id)
    );
    assert!(
        store
            .active_or_unconfirmed_subagents_for_account("")
            .await
            .unwrap()
            .iter()
            .any(|r| r.subagent_id == sub_id)
    );
    store.delete_session(&parent).await.unwrap();
    store.delete_session(&child).await.unwrap();
    let _ = store.purge_deleted(-1).await.unwrap();
    assert!(
        store
            .subagent_session(&parent, &sub_id)
            .await
            .unwrap()
            .is_some(),
        "unconfirmed failed subagent must block hard-delete"
    );

    // Confirm failed cleanup -> excluded from reconciler/revocation and purgeable.
    store
        .mark_subagent_failed_confirmed(&sub_id, "child crashed", 1_100_200)
        .await
        .unwrap();
    assert!(
        !store
            .non_terminal_or_unconfirmed_subagents()
            .await
            .unwrap()
            .iter()
            .any(|r| r.subagent_id == sub_id)
    );
    assert!(
        !store
            .active_or_unconfirmed_subagents_for_account("")
            .await
            .unwrap()
            .iter()
            .any(|r| r.subagent_id == sub_id)
    );
    let purged = store.purge_deleted(-1).await.unwrap();
    assert!(
        purged >= 2,
        "expected confirmed failed sessions purged, got {purged}"
    );
}

/// Swarms keep their members in the ledger, but each worker starts as a
/// subagent. That row alone gives it its place on the Machine and holds back
/// the end of its account's revocation, so neither check may add the members.
async fn run_swarm_worker_tests(store: &Store, suffix: &str) {
    let machine = format!("swarm-{suffix}");
    let worker = |parent: &str, at: i64, machine: &str| {
        let mut start = start_req(
            &format!("sub-{parent}-{at}"),
            parent,
            &format!("child-{parent}-{at}"),
            &format!("op-{at}"),
            machine,
        );
        // What `start_subagent` stores for a swarm member.
        start.type_name = "swarm".to_owned();
        start
    };
    for place in 0..=MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE {
        let parent = format!("lead-{suffix}-{}", place / MAX_ACTIVE_TIER_B_PER_PARENT);
        let start = worker(&parent, place, &machine);
        if place % MAX_ACTIVE_TIER_B_PER_PARENT == 0 {
            insert_session(store, &parent).await;
        }
        insert_session(store, &start.child_session_id).await;
        let admitted = store.admit_subagent_start(start).await.unwrap();
        if place < MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE {
            assert!(matches!(admitted, AdmitSubagentStartOutcome::Admitted(_)));
        } else {
            assert_eq!(admitted, AdmitSubagentStartOutcome::MachineActiveLimit);
        }
    }

    let owner = format!("owner-{suffix}");
    let change = async |operation: &str, expected_revision, change| {
        let mutation = Mutation {
            expected_revision,
            change,
        };
        let changed = store.mutate_provider_accounts(&owner, operation, &mutation);
        let MutationResult::Applied(receipt) = changed.await.unwrap() else {
            panic!("{operation} was not applied");
        };
        receipt
    };
    let create = Change::Create {
        provider_id: "codex".into(),
        label: "Swarm".into(),
    };
    let created = change("op-create", 0, create).await;
    let account = created.account_id.clone();
    let parent = format!("lead-{suffix}-account");
    insert_session(store, &parent).await;
    let mut start = worker(&parent, 0, &format!("account-{suffix}"));
    start.owner_user_id.clone_from(&owner);
    account.as_str().clone_into(&mut start.provider_account_id);
    let subagent = start.subagent_id.clone();
    insert_session(store, &start.child_session_id).await;
    let admitted = store.admit_subagent_start(start).await.unwrap();
    assert!(matches!(admitted, AdmitSubagentStartOutcome::Admitted(_)));

    let revoke = Change::BeginRevocation { id: account };
    change("op-revoke", created.registry.revision, revoke).await;
    let completed = async || {
        let completed = store.complete_provider_revocation(&owner, "op-revoke");
        completed.await.unwrap()
    };
    assert!(!completed().await, "the worker still runs");
    let killed = store.confirm_subagent_killed(&subagent, 2_000_000);
    killed.await.unwrap();
    assert!(completed().await, "nothing else holds the account");
}

/// A person ends the wait for each of them. Only one that is to stop becomes killed.
#[tokio::test]
async fn one_that_failed_stays_failed_when_a_person_ends_it() {
    let store = open_store("sqlite::memory:").await;
    insert_session(&store, "parent").await;
    for failed in [true, false] {
        let (id, child) = (format!("sub-{failed}"), format!("child-{failed}"));
        insert_session(&store, &child).await;
        let start = start_req(&id, "parent", &child, &format!("op-{failed}"), "far");
        store.admit_subagent_start(start).await.unwrap();
        let running = store.mark_subagent_running(&id, 1, Some("/w"), None, 1_100_000);
        running.await.unwrap().expect("running");
        assert!(!store.end_subagent_by_hand(&id, 2_000_000).await.unwrap());
        let outcome = SettleSubagentTurn {
            subagent_id: id.clone(),
            expected_turn_seq: 1,
            next_session_state: SubagentState::Failed,
            turn_state: SubagentTurnState::Failed,
            report: None,
            error: Some("child crashed".to_owned()),
            notice_text: Some("it crashed".to_owned()),
            current_parent_clear_generation: 0,
            now_ms: 1_100_100,
        };
        store.settle_subagent_turn(outcome).await.unwrap().unwrap();
        if !failed {
            let stopping = store.mark_subagent_stopping("parent", &id, 1_100_200);
            stopping.await.unwrap().expect("stopping");
        }
        assert!(store.end_subagent_by_hand(&id, 2_000_000).await.unwrap());
        assert!(!store.end_subagent_by_hand(&id, 2_000_000).await.unwrap());
        let ended = store.subagent_session_by_id(&id).await.unwrap().unwrap();
        assert_eq!(ended.cleanup_state, SubagentCleanupState::Confirmed);
        assert_eq!(ended.last_error.as_deref(), Some("child crashed"));
        assert_eq!(ended.state == SubagentState::Failed, failed);
        let completion = completion_id_for_subagent_turn(&id, 1);
        let notice = store.subagent_notice("parent", &completion).await.unwrap();
        let waits = notice.unwrap().state == NoticeDeliveryState::Enqueued;
        assert_eq!(waits, failed, "the parent still hears of a failure");
    }
}

/// Its Machine confirms the end of a failed one while a person ends it.
#[tokio::test]
async fn a_failure_that_is_confirmed_meanwhile_is_not_made_a_kill() {
    use crate::store::observed_sql as sql;
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("main").display());
    let store = open_store(&url).await;
    for id in ["parent", "child"] {
        insert_session(&store, id).await;
    }
    let start = start_req("sub", "parent", "child", "op", "far");
    store.admit_subagent_start(start).await.unwrap();
    let stopping = store.mark_subagent_stopping("parent", "sub", 1_100_200);
    stopping.await.unwrap().expect("stopping");
    let mut tx = sql::immediate(&store.sqlite().pool, "test").await.unwrap();
    let confirms = "UPDATE subagent_sessions SET state='failed',cleanup_state='confirmed'";
    sql::query(confirms).execute(&mut *tx).await.unwrap();
    let by_hand = store.end_subagent_by_hand("sub", 2_000_000);
    let confirmed = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        sql::commit(tx).await.unwrap();
    };
    let (ended, ()) = tokio::join!(by_hand, confirmed);
    assert!(!ended.unwrap(), "it had ended already");
    let row = store.subagent_session_by_id("sub").await.unwrap().unwrap();
    assert_eq!(row.state, SubagentState::Failed);
}

async fn run_conformance(url: &str) {
    let store = open_store(url).await;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    run_clear_tests(&store, &suffix).await;
    run_lifecycle_and_notice_tests(&store, &suffix).await;
    run_hard_delete_and_caps_tests(&store, &suffix).await;
    run_failed_cleanup_tests(&store, &suffix).await;
    run_swarm_worker_tests(&store, &suffix).await;
}

#[tokio::test]
async fn sqlite_subagents_conformance() {
    Box::pin(run_conformance("sqlite::memory:")).await;
}

fn worktree_fixture_git(repository: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(repository)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Cowboy test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn dirty_child_worktree() -> (tempfile::TempDir, std::path::PathBuf) {
    let repository = tempfile::tempdir().unwrap();
    let worktree = repository.path().join("child");
    worktree_fixture_git(repository.path(), &["init", "--initial-branch=main"]);
    worktree_fixture_git(
        repository.path(),
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "fixture"],
    );
    worktree_fixture_git(
        repository.path(),
        &[
            "worktree",
            "add",
            "-b",
            "durable-child",
            worktree.to_str().unwrap(),
            "HEAD",
        ],
    );
    let edit = worktree.join("local-change.txt");
    std::fs::write(&edit, "unsaved work from the child").unwrap();
    (repository, worktree)
}

async fn request_unconfirmed_cancel(
    store: &Store,
    parent: &str,
    child: &str,
    sub: &str,
) -> (SubagentStopTarget, String) {
    store
        .record_subagent_turn_delivery(
            child,
            &format!("subagent-turn:{sub}:1"),
            "worker-1",
            "turn-1",
        )
        .await
        .unwrap();
    let target = store
        .subagent_turn(sub, 1)
        .await
        .unwrap()
        .unwrap()
        .stop_target()
        .unwrap();
    assert_eq!(
        store
            .request_subagent_cancel(parent, sub, &target, "op-stop-1", 15)
            .await
            .unwrap()
            .as_deref(),
        Some("requested")
    );
    let id = cancel_command_id(parent, sub, 1, "op-stop-1");
    store
        .record_subagent_cancel_outcome(child, &id, "queued", None)
        .await
        .unwrap();
    store
        .record_subagent_cancel_outcome(child, &id, "not_delivered", Some("ACP did not confirm"))
        .await
        .unwrap();
    let row = store.subagent_turn(sub, 1).await.unwrap().unwrap();
    assert_eq!(row.cancel_state.as_deref(), Some("not_delivered"));
    assert_eq!(
        store
            .subagent_session(parent, sub)
            .await
            .unwrap()
            .unwrap()
            .state,
        SubagentState::Running
    );
    store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: sub.to_owned(),
            expected_turn_seq: 1,
            turn_state: SubagentTurnState::Completed,
            next_session_state: SubagentState::Idle,
            report: Some("done".into()),
            error: None,
            notice_text: None,
            current_parent_clear_generation: 0,
            now_ms: 20,
        })
        .await
        .unwrap()
        .unwrap();

    (target, id)
}

async fn idle_child_send_races_with_trash(store: &Store, parent: &str, sub: &str) {
    store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: sub.to_owned(),
            expected_turn_seq: 2,
            next_session_state: SubagentState::Idle,
            turn_state: SubagentTurnState::Completed,
            report: None,
            error: None,
            notice_text: None,
            current_parent_clear_generation: 0,
            now_ms: 45,
        })
        .await
        .unwrap()
        .unwrap();

    let ids = [parent.to_owned()];
    let send = AdmitSubagentTurn {
        parent_session_id: parent.to_owned(),
        subagent_id: sub.to_owned(),
        operation_id: "start-turn-3".into(),
        args_hash: "racing-follow-up".into(),
        prompt_preview: "Race Trash".into(),
        now_ms: 50,
    };
    let (trash, child) = tokio::join!(
        store.trash_idle_sessions(&ids, &[], &[], 50),
        store.admit_subagent_turn(send),
    );
    if trash.unwrap() {
        assert!(child.unwrap_err().to_string().contains("Trash"));
        assert!(store.subagent_turn(sub, 3).await.unwrap().is_none());
    } else {
        assert!(matches!(
            child.unwrap(),
            AdmitSubagentTurnOutcome::Admitted { .. }
        ));
    }
}

async fn run_trash_and_turn_target_contract(url: &str) {
    let store = open_store(url).await;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let parent = format!("parent-tasks-{suffix}");
    let child = format!("child-tasks-{suffix}");
    let sub = format!("sub-{suffix}");
    insert_session(&store, &parent).await;
    insert_session(&store, &child).await;
    let admitted = store
        .admit_subagent_start(start_req(&sub, &parent, &child, "start", &parent))
        .await
        .unwrap();
    assert!(matches!(admitted, AdmitSubagentStartOutcome::Admitted(_)));

    let (repository, worktree) = dirty_child_worktree();
    store
        .mark_subagent_running(&sub, 1, worktree.to_str(), Some("durable-child"), 10)
        .await
        .unwrap()
        .unwrap();
    let (target, id) = request_unconfirmed_cancel(&store, &parent, &child, &sub).await;

    let ids = [parent.clone()];
    assert!(store.trash_idle_sessions(&ids, &[], &[], 30).await.unwrap());
    assert_eq!(
        store
            .subagent_session(&parent, &sub)
            .await
            .unwrap()
            .unwrap()
            .state,
        SubagentState::Idle
    );
    store.set_sessions_trashed(&ids, None).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("local-change.txt")).unwrap(),
        "unsaved work from the child"
    );
    assert!(
        worktree_fixture_git(repository.path(), &["worktree", "list", "--porcelain"])
            .contains("refs/heads/durable-child")
    );
    let follow_up = store
        .admit_subagent_turn(AdmitSubagentTurn {
            parent_session_id: parent.clone(),
            subagent_id: sub.clone(),
            operation_id: "start-turn-2".into(),
            args_hash: "follow-up".into(),
            prompt_preview: "Follow up".into(),
            now_ms: 35,
        })
        .await
        .unwrap();
    assert!(matches!(
        follow_up,
        AdmitSubagentTurnOutcome::Admitted { .. }
    ));
    store
        .record_subagent_turn_delivery(
            &child,
            &format!("subagent-turn:{sub}:2"),
            "worker-2",
            "turn-2",
        )
        .await
        .unwrap();
    assert!(
        store
            .request_subagent_cancel(&parent, &sub, &target, "stale", 40)
            .await
            .unwrap()
            .is_none()
    );
    store
        .record_subagent_cancel_outcome(&child, &id, "accepted", None)
        .await
        .unwrap();
    let current = store.subagent_turn(&sub, 2).await.unwrap().unwrap();
    assert_eq!(current.delivery_turn_id.as_deref(), Some("turn-2"));
    assert_eq!(current.cancel_state, None);
    idle_child_send_races_with_trash(&store, &parent, &sub).await;
}

#[tokio::test]
async fn sqlite_trash_and_turn_target_contract() {
    run_trash_and_turn_target_contract("sqlite::memory:").await;
}

async fn echo_parent_notice(store: &Store, parent: &str, cid: &str, text: &str) {
    let echo_ev = Envelope {
        session_id: parent.to_owned(),
        seq: 10,
        cmid: Some(cid.to_owned()),
        event: Event::Update {
            update: json!({
                "sessionUpdate": "user_message_chunk",
                "content": { "type": "text", "text": text }
            }),
        },
    };
    let turn_end = Envelope {
        session_id: parent.to_owned(),
        seq: 11,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "EndTurn".to_owned(),
            usage: None,
        },
    };
    let highwaters = HashMap::from([(parent.to_owned(), 11u64)]);
    store
        .upsert_event_batch(&[echo_ev, turn_end], &highwaters)
        .await
        .unwrap();
    let after_end = store
        .call_notice_by_parent_completion_id(parent, cid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_end.state, NoticeDeliveryState::Consumed);
    assert_eq!(after_end.echo_seq, Some(10));
    assert_eq!(
        store.call_notice_echo_outcome(parent, cid).await.unwrap(),
        NoticeEchoEvidence::Echoed {
            echo_seq: 10,
            turn_completed: Some(true),
            superseded_by_user_turn: false,
        }
    );
}

#[tokio::test]
async fn confirmed_failure_keeps_parent_notice_after_late_cleanup() {
    for in_flight in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("store.db").display()
        );
        let store = open_store(&url).await;
        let (parent, child, id) = ("parent", "child", "sub");
        insert_session(&store, parent).await;
        insert_session(&store, child).await;
        store
            .admit_subagent_start(start_req(id, parent, child, "start", "runtime"))
            .await
            .unwrap();
        store
            .mark_subagent_running(id, 1, None, None, 1_000_100)
            .await
            .unwrap()
            .unwrap();
        let text = "Child failed\nFull report with details and a final line.";
        store
            .settle_subagent_turn(SettleSubagentTurn {
                subagent_id: id.into(),
                expected_turn_seq: 1,
                next_session_state: SubagentState::Failed,
                turn_state: SubagentTurnState::Failed,
                report: None,
                error: Some("failed".into()),
                notice_text: Some(text.into()),
                current_parent_clear_generation: 0,
                now_ms: 1_000_200,
            })
            .await
            .unwrap()
            .unwrap();
        let cid = completion_id_for_subagent_turn(id, 1);
        if in_flight {
            assert!(matches!(
                store
                    .begin_call_notice_dispatch(parent, &cid, "first", 1_000_300)
                    .await
                    .unwrap(),
                DispatchClaim::Claimed(_)
            ));
        }
        store
            .mark_subagent_stopping(parent, id, 1_000_400)
            .await
            .unwrap()
            .unwrap();
        let failed = store
            .mark_subagent_failed_confirmed(id, "failed", 1_000_500)
            .await
            .unwrap()
            .unwrap();
        // A stop already in progress finishes after failure cleanup.
        store.confirm_subagent_killed(id, 1_000_600).await.unwrap();
        drop(store);

        let store = open_store(&url).await;
        let notices = store
            .unsettled_subagent_notices_page(None, 10)
            .await
            .unwrap();
        assert_eq!(notices.len(), 1, "parent lost the failure notice");
        assert_eq!(notices[0].completion_id, cid);
        assert_eq!(notices[0].notice_text, text);
        assert_eq!(notices[0].dispatch_started_at_ms.is_some(), in_flight);
        let row = store.subagent_session(parent, id).await.unwrap().unwrap();
        assert_eq!(row.state, SubagentState::Failed);
        assert_eq!(row.snapshot_revision, failed.snapshot_revision);
        if !in_flight {
            assert!(matches!(
                store
                    .begin_call_notice_dispatch(parent, &cid, "first", 1_000_700)
                    .await
                    .unwrap(),
                DispatchClaim::Claimed(_)
            ));
        }
        assert!(matches!(
            store
                .begin_call_notice_dispatch(parent, &cid, "second", 1_000_800)
                .await
                .unwrap(),
            DispatchClaim::AlreadyHandled(_)
        ));
        if !in_flight {
            echo_parent_notice(&store, parent, &cid, &notices[0].notice_text).await;
            drop(store);
            let reopened = open_store(&url).await;
            let delivered = reopened
                .subagent_notice(parent, &cid)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(delivered.state, NoticeDeliveryState::Consumed);
            assert_eq!(delivered.echo_seq, Some(10));
            assert_eq!(delivered.notice_text, text);
            assert!(
                reopened
                    .unsettled_subagent_notices_page(None, 10)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
