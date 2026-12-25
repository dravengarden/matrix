//! Conformance tests for `background_commands` and `background_command_notices`
//! covering both SQLite and PostgreSQL (`just test-postgres`).

use std::collections::HashMap;

use serde_json::json;

use super::*;
use crate::account_controls::AccountState;
use crate::agent_model::Event;
use crate::model::{Envelope, SessionMeta};
use crate::store::account_controls::StateChange;
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use crate::store::{DispatchClaim, NoticeDeliveryState, NoticeEchoEvidence, Store};

async fn open_store(url: &str) -> Store {
    let root = std::env::temp_dir().join(format!("cowboy-bg-store-{}", uuid::Uuid::new_v4()));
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
        "title": "bg-test",
        "origin": "api",
        "status": "running"
    }))
    .unwrap();
    store.insert_session(&meta).await.unwrap();
}

#[allow(clippy::too_many_lines)]
async fn run_conformance(url: &str) {
    let store = open_store(url).await;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let owner = format!("owner-{suffix}");
    let sess = format!("sess-{suffix}");
    let sess2 = format!("sess2-{suffix}");
    insert_session(&store, &sess).await;
    insert_session(&store, &sess2).await;

    // 1. Admit, NUL stripping, idempotent replay, and args_hash conflict.
    let cmd_id = format!("bg-{suffix}-1");
    let req = AdmitBackgroundCommand {
        command_id: cmd_id.clone(),
        session_id: sess.clone(),
        owner_user_id: owner.clone(),
        provider_account_id: String::new(),
        target_machine_id: "hawk".into(),
        operation_id: "op-1".into(),
        args_hash: "hash-a".into(),
        expected_clear_generation: Some(0),
        command_preview: "echo hi\0nul".into(),
        cwd: "/tmp/work".into(),
        deadline_ms: 2_000_000,
        now_ms: 1_000_000,
    };
    let AdmitBackgroundCommandOutcome::Admitted(rec) =
        store.admit_background_command(req.clone()).await.unwrap()
    else {
        panic!("expected Admitted");
    };
    assert_eq!(rec.command_preview, "echo hinul");
    assert_eq!(rec.state, BackgroundCommandState::Starting);
    assert_eq!(rec.cleanup_state, BackgroundCleanupState::Pending);

    let AdmitBackgroundCommandOutcome::Replayed(replayed) =
        store.admit_background_command(req.clone()).await.unwrap()
    else {
        panic!("expected Replayed");
    };
    assert_eq!(replayed.command_id, cmd_id);

    let mut conflict = req.clone();
    conflict.args_hash = "hash-b".into();
    let AdmitBackgroundCommandOutcome::Refused { code, .. } =
        store.admit_background_command(conflict).await.unwrap()
    else {
        panic!("expected operation_conflict");
    };
    assert_eq!(code, "operation_conflict");

    // 2. Running -> terminal settlement -> notice dispatch -> transcript echo + TurnEnd projection.
    assert!(
        store
            .mark_background_command_running(&cmd_id, 1_000_100, 2_000_000, 1_000_100)
            .await
            .unwrap()
    );
    let settled = store
        .settle_background_command(SettleBackgroundCommand {
            command_id: cmd_id.clone(),
            state: BackgroundCommandState::Completed,
            cleanup_state: BackgroundCleanupState::Confirmed,
            exit_code: Some(0),
            reason: None,
            output_preview: Some("ok\0done".into()),
            output_total_bytes: 7,
            output_truncated: false,
            finished_at_ms: 1_005_000,
            now_ms: 1_005_000,
            enqueue_notice: true,
            notice_text: Some("[Cowboy] bg command completed".into()),
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.output_preview.as_deref(), Some("okdone"));

    let cid = completion_id_for_bg_command(&cmd_id);
    let notice = store
        .background_command_notice(&sess, &cid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice.state, NoticeDeliveryState::Enqueued);
    let open = store.open_background_command_notices().await.unwrap();
    assert_eq!(open, [(sess.clone(), cmd_id.clone())]);

    // Generalized notice delivery engine claims and projects `bg-command-notice:*`.
    let DispatchClaim::Claimed(_) = store
        .begin_call_notice_dispatch(&sess, &cid, "cmd-bg-1", 1_006_000)
        .await
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    let echo_env = Envelope {
        session_id: sess.clone(),
        seq: 10,
        cmid: Some(cid.clone()),
        event: Event::Update {
            update: json!({
                "sessionUpdate": "user_message_chunk",
                "content": { "type": "text", "text": "[Cowboy] bg command completed" }
            }),
        },
    };
    let turn_end_env = Envelope {
        session_id: sess.clone(),
        seq: 11,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "EndTurn".into(),
            usage: None,
        },
    };
    let highwaters = HashMap::from([(sess.clone(), 11u64)]);
    store
        .upsert_event_batch(&[echo_env, turn_end_env], &highwaters)
        .await
        .unwrap();
    let after_turn = store
        .call_notice_by_parent_completion_id(&sess, &cid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_turn.state, NoticeDeliveryState::Consumed);
    assert_eq!(after_turn.reason.as_deref(), Some("turn_completed"));
    assert_eq!(after_turn.echo_seq, Some(10));
    let open = store.open_background_command_notices().await.unwrap();
    assert!(open.is_empty(), "a consumed notice is no longer open");

    let echo = store.call_notice_echo_outcome(&sess, &cid).await.unwrap();
    assert_eq!(
        echo,
        NoticeEchoEvidence::Echoed {
            echo_seq: 10,
            turn_completed: Some(true),
            superseded_by_user_turn: false,
        }
    );

    // 3. Account admission serialization (enabled, suspended control, revoking).
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            &owner,
            &format!("op-add-{suffix}"),
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "antigravity".into(),
                    label: "test-acct".into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected Applied");
    };
    let acc_id = created.account_id;

    // Set Suspended control -> must refuse with `account_suspended`.
    store
        .set_account_state(&StateChange {
            account_id: acc_id.as_str(),
            owner_user_id: &owner,
            provider_id: "antigravity",
            state: AccountState::Suspended,
            reason: "suspended",
            until_ms: None,
            expected_revision: Some(0),
            fence: None,
            now_ms: 1_010_000,
        })
        .await
        .unwrap()
        .expect("control created");
    let suspended = store
        .admit_background_command(AdmitBackgroundCommand {
            command_id: format!("bg-{suffix}-susp"),
            session_id: sess.clone(),
            owner_user_id: owner.clone(),
            provider_account_id: acc_id.as_str().to_owned(),
            target_machine_id: "hawk".into(),
            operation_id: "op-susp".into(),
            args_hash: "h-susp".into(),
            expected_clear_generation: None,
            command_preview: "echo nope".into(),
            cwd: "/tmp/work".into(),
            deadline_ms: 2_000_000,
            now_ms: 1_010_100,
        })
        .await
        .unwrap();
    assert!(matches!(
        suspended,
        AdmitBackgroundCommandOutcome::Refused {
            code: "account_suspended",
            ..
        }
    ));

    // Restore control to Ok and fill session capacity (4).
    store
        .set_account_state(&StateChange {
            account_id: acc_id.as_str(),
            owner_user_id: &owner,
            provider_id: "antigravity",
            state: AccountState::Ok,
            reason: "cleared",
            until_ms: None,
            expected_revision: Some(1),
            fence: None,
            now_ms: 1_010_200,
        })
        .await
        .unwrap()
        .expect("control cleared");
    for i in 0..MAX_CONCURRENT_PER_SESSION {
        let res = store
            .admit_background_command(AdmitBackgroundCommand {
                command_id: format!("bg-{suffix}-cap-{i}"),
                session_id: sess.clone(),
                owner_user_id: owner.clone(),
                provider_account_id: acc_id.as_str().to_owned(),
                target_machine_id: "hawk".into(),
                operation_id: format!("op-cap-{i}"),
                args_hash: format!("h-cap-{i}"),
                expected_clear_generation: None,
                command_preview: "sleep 10".into(),
                cwd: "/tmp/work".into(),
                deadline_ms: 2_000_000,
                now_ms: 1_010_300 + i,
            })
            .await
            .unwrap();
        assert!(matches!(res, AdmitBackgroundCommandOutcome::Admitted(_)));
    }
    let fifth = store
        .admit_background_command(AdmitBackgroundCommand {
            command_id: format!("bg-{suffix}-cap-extra"),
            session_id: sess.clone(),
            owner_user_id: owner.clone(),
            provider_account_id: acc_id.as_str().to_owned(),
            target_machine_id: "hawk".into(),
            operation_id: "op-cap-extra".into(),
            args_hash: "h-cap-extra".into(),
            expected_clear_generation: None,
            command_preview: "sleep 10".into(),
            cwd: "/tmp/work".into(),
            deadline_ms: 2_000_000,
            now_ms: 1_010_400,
        })
        .await
        .unwrap();
    assert!(matches!(
        fifth,
        AdmitBackgroundCommandOutcome::Refused {
            code: "session_capacity",
            ..
        }
    ));

    // Begin revocation: admission on another session must refuse with `account_unavailable`,
    // and `complete_provider_revocation` must return `Ok(false)` while active bg commands exist.
    let rev_op = format!("op-rev-{suffix}");
    let MutationResult::Applied(_) = store
        .mutate_provider_accounts(
            &owner,
            &rev_op,
            &Mutation {
                expected_revision: created.registry.revision,
                change: Change::BeginRevocation { id: acc_id.clone() },
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected BeginRevocation Applied");
    };
    let rev_refused = store
        .admit_background_command(AdmitBackgroundCommand {
            command_id: format!("bg-{suffix}-rev"),
            session_id: sess2.clone(),
            owner_user_id: owner.clone(),
            provider_account_id: acc_id.as_str().to_owned(),
            target_machine_id: "hawk".into(),
            operation_id: "op-rev-start".into(),
            args_hash: "h-rev".into(),
            expected_clear_generation: None,
            command_preview: "echo nope".into(),
            cwd: "/tmp/work".into(),
            deadline_ms: 2_000_000,
            now_ms: 1_010_500,
        })
        .await
        .unwrap();
    assert!(matches!(
        rev_refused,
        AdmitBackgroundCommandOutcome::Refused {
            code: "account_unavailable",
            ..
        }
    ));
    assert!(
        !store
            .complete_provider_revocation(&owner, &rev_op)
            .await
            .unwrap(),
        "complete_provider_revocation must refuse while active bg commands exist"
    );

    // 4. Transcript Clear marks active bg commands `stopping` and advances clear generation.
    store
        .clear_conversation(&sess, 1_020_000, None, None, None)
        .await
        .unwrap();
    let after_clear = store
        .background_command(&sess, &format!("bg-{suffix}-cap-0"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_clear.state, BackgroundCommandState::Stopping);

    // Settling a pre-clear command after Clear must insert notice as `consumed(session_cleared)`.
    store
        .settle_background_command(SettleBackgroundCommand {
            command_id: format!("bg-{suffix}-cap-0"),
            state: BackgroundCommandState::Stopped,
            cleanup_state: BackgroundCleanupState::Confirmed,
            exit_code: None,
            reason: Some("session_cleared".into()),
            output_preview: None,
            output_total_bytes: 0,
            output_truncated: false,
            finished_at_ms: 1_021_000,
            now_ms: 1_021_000,
            enqueue_notice: true,
            notice_text: Some("stopped".into()),
        })
        .await
        .unwrap();
    let post_clear_notice = store
        .background_command_notice(
            &sess,
            &completion_id_for_bg_command(&format!("bg-{suffix}-cap-0")),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(post_clear_notice.state, NoticeDeliveryState::Consumed);
    assert_eq!(post_clear_notice.reason.as_deref(), Some("session_cleared"));
}

#[tokio::test]
async fn sqlite_background_commands_conformance() {
    Box::pin(run_conformance("sqlite::memory:")).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_background_commands_conformance() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
    Box::pin(run_conformance(&url)).await;
}

async fn run_trash_admission_race(url: &str) {
    let store = open_store(url).await;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let session = format!("trash-{suffix}");
    insert_session(&store, &session).await;
    let ids = [session.clone()];
    let command = AdmitBackgroundCommand {
        command_id: format!("bg-{suffix}"),
        session_id: session.clone(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        target_machine_id: "hawk".into(),
        operation_id: "start".into(),
        args_hash: "args".into(),
        expected_clear_generation: Some(0),
        command_preview: "sleep 1".into(),
        cwd: "/tmp/work".into(),
        deadline_ms: 2_000_000,
        now_ms: 1_000_000,
    };
    let (trash, admit) = tokio::join!(
        store.trash_idle_sessions(&ids, &[], &[], 1_000_001),
        store.admit_background_command(command)
    );
    let trashed = trash.unwrap();
    let admitted = matches!(admit.unwrap(), AdmitBackgroundCommandOutcome::Admitted(_));
    assert_ne!(trashed, admitted, "Trash and task admission must serialize");
}

#[tokio::test]
async fn sqlite_task_admission_racing_trash() {
    run_trash_admission_race("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_task_admission_racing_trash() {
    run_trash_admission_race(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
}
