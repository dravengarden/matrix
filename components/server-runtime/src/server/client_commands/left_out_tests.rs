use super::*;
use crate::core::{Outbound, SessionMark};
use crate::prompt_origin::RequestCaller;
use crate::server::{capability_exposure::test_support::OWNER_ID, client_ws, peer_notices};

const SESSION: &str = "left-out";
const REASON: &str = "there is no ledger";

/// What the client hears about its command: the message ID with the reason, or
/// an error of the session.
async fn refusal(state: &Arc<AppState>, command: serde_json::Value) -> Option<String> {
    let principal = ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let mut frames = state.hub.subscribe();
    let person = RequestCaller::Person;
    let held = &mut Default::default();
    client_ws::handle_command(state, &principal, &person, &command.to_string(), held, None).await;
    while let Ok(frame) = frames.try_recv() {
        match frame.outbound() {
            Outbound::CommandResult {
                cmid,
                outcome: CommandOutcome::Rejected,
                message,
                ..
            } => {
                assert_eq!(Some(cmid.as_str()), command["cmid"].as_str());
                return Some(message.clone());
            }
            Outbound::Error { message, .. } => return Some(message.clone()),
            _ => {}
        }
    }
    None
}

#[tokio::test]
async fn a_command_for_a_session_that_was_left_out_is_refused_with_the_reason() {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let mut meta = crate::store::fixtures::session(SESSION);
    meta.status = Status::Exited;
    meta.owner_user_id = Some(OWNER_ID.to_owned());
    let submit = serde_json::json!({
        "type": "submit", "session_id": SESSION, "text": "go on", "cmid": "op-1",
    });
    let mark = SessionMark::Unavailable(REASON.into());
    state.hub.leave_out(SESSION, Some(meta.clone()), mark);
    let refused = Some(REASON.to_owned());
    assert_eq!(refusal(state, submit.clone()).await, refused);

    // The same for one that can be read while every session is held.
    state.hub.admit_left_out([SESSION]);
    assert!(state.hub.project_persisted_session(meta));
    state.hub.hold_every_session(REASON.into());
    state.hub.show_held(SESSION);
    let about = |kind: &str| serde_json::json!({"type": kind, "session_id": SESSION});
    let items =
        |kind: &str| serde_json::json!({"type": kind, "session_ids": [SESSION], "folder_ids": []});
    for command in [
        submit,
        about("cancel"),
        about("clear_queue"),
        about("reset_session"),
        about("delete_session"),
        items("trash_items"),
        items("restore_items"),
        items("purge_items"),
    ] {
        let case = command.to_string();
        assert_eq!(refusal(state, command).await, refused, "{case}");
    }
    assert_eq!(refusal(state, about("open_session")).await, None);
    assert_eq!(state.hub.status(SESSION), Some(Status::Exited));
}
