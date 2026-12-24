use super::*;
use crate::machine_control::MachineControl;
use crate::store::Store;
use crate::store::background_commands::{BackgroundCommandState, SettleBackgroundCommand};
use axum::http::header::CACHE_CONTROL;
use serde_json::json;

async fn passive_output_contract(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let session = format!("passive-task-{}", uuid::Uuid::new_v4());
    let command = format!("bg-{session}");
    store
        .insert_session(
            &serde_json::from_value(json!({
                "id": session,
                "title": "Task output",
                "provider": "antigravity",
                "machine_id": "hawk",
                "cwd": "/workspace",
                "origin": "api",
                "status": "exited"
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let admission = store
        .admit_background_command(AdmitBackgroundCommand {
            command_id: command.clone(),
            session_id: session.clone(),
            owner_user_id: "system".into(),
            provider_account_id: String::new(),
            target_machine_id: "hawk".into(),
            operation_id: "operation".into(),
            args_hash: "digest".into(),
            expected_clear_generation: Some(0),
            command_preview: "fixture".into(),
            cwd: "/workspace".into(),
            deadline_ms: 2_000,
            now_ms: 1_000,
        })
        .await
        .unwrap();
    assert!(matches!(
        admission,
        AdmitBackgroundCommandOutcome::Admitted(_)
    ));
    store
        .settle_background_command(SettleBackgroundCommand {
            command_id: command.clone(),
            state: BackgroundCommandState::Completed,
            cleanup_state: BackgroundCleanupState::Confirmed,
            exit_code: Some(0),
            reason: None,
            output_preview: Some("你好".into()),
            output_total_bytes: 6,
            output_truncated: false,
            finished_at_ms: 1_100,
            now_ms: 1_100,
            enqueue_notice: true,
            notice_text: Some("[Cowboy] Fixture finished".into()),
        })
        .await
        .unwrap()
        .unwrap();

    let notice = completion_id_for_bg_command(&command);
    let before = store
        .background_command_notice(&session, &notice)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.state, NoticeDeliveryState::Enqueued);
    let (view, terminal) = fetch_command_output(
        &store,
        &MachineControl::default(),
        &session,
        &command,
        3,
        32_768,
        0,
    )
    .await
    .unwrap();
    assert!(terminal.is_none());
    assert_eq!(view.output, "好");
    assert_eq!(view.next_offset, 6);
    let response =
        super::super::session_tasks::output_response(&format!("target_bg_command:{command}"), view);
    assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    assert_eq!(
        store
            .background_command_notice(&session, &notice)
            .await
            .unwrap()
            .unwrap(),
        before
    );
}

#[tokio::test]
async fn sqlite_task_output_keeps_command_completion_notices() {
    passive_output_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_task_output_keeps_command_completion_notices() {
    passive_output_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
}
