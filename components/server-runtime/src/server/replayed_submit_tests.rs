use super::*;
use crate::core::{Hub, Outbound};
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord, RequestCaller};

const SESSION: &str = "replayed-submit";

/// What the Hub says about `cmid` when a browser resends its `submit`.
async fn confirmed_on_replay(state: &Arc<AppState>, cmid: &str) -> bool {
    let principal = ProductPrincipal {
        user_id: capability_exposure::test_support::OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let command = serde_json::json!({
        "type": "submit", "session_id": SESSION, "text": "keep going", "cmid": cmid,
    })
    .to_string();
    let mut frames = state.hub.subscribe();
    assert!(
        client_ws::handle_command(
            state,
            &principal,
            &RequestCaller::Person,
            &command,
            &mut Default::default(),
            None,
        )
        .await
    );
    let mut answered = false;
    while let Ok(frame) = frames.try_recv() {
        if let Outbound::SyncPatch { confirmed, .. } = frame.outbound() {
            answered |= confirmed.iter().any(|id| id == cmid);
        }
    }
    answered
}

/// A phone suspended before its acknowledgement resends hours later, after a
/// restart and more transcript than the hot log holds. The stored echo must
/// answer it; a dispatch that never echoed must stay unconfirmed.
#[tokio::test]
async fn a_replayed_submit_is_settled_by_its_stored_echo() {
    let hub = Hub::new();
    let fixture = peer_notices::tests::document_fixture_with_hub_url(hub.clone(), None).await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let mut meta = crate::store::fixtures::session(SESSION);
    meta.status = Status::Exited;
    meta.owner_user_id = Some(capability_exposure::test_support::OWNER_ID.to_owned());
    store.insert_session(&meta).await.unwrap();
    restore_hub_from_store(store, &hub).await.unwrap();
    hub.ensure_resident(SESSION, "test").await.unwrap();

    // Stored after the Hub loaded its tail, so the hot log lacks these echoes
    // exactly as it does once they have been trimmed.
    for (seq, cmid) in [(1, "op-echoed"), (2, "op-evicted")] {
        let echo = serde_json::json!({
            "kind": "update", "cmid": cmid,
            "update": {
                "sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": "keep going"},
            },
        });
        store
            .execute_for_test(&format!(
                "INSERT INTO events (session_id, seq, payload) VALUES ('{SESSION}', {seq}, '{echo}')"
            ))
            .await
            .unwrap();
    }
    for (at, cmid) in [(1, "op-echoed"), (2, "op-evicted"), (3, "op-unechoed")] {
        let record = PromptDispatchRecord {
            session_id: SESSION.into(),
            cmid: cmid.into(),
            origin: DeliveryOrigin::Owner,
            trigger: DeliveryOrigin::Owner,
            dispatched_at_ms: at,
            undelivered_retired: false,
            dispatch_seq: 0,
        };
        store.record_prompt_dispatch(&record).await.unwrap();
        // The Hub keeps a bounded number of dispatches per session.
        if cmid != "op-evicted" {
            hub.hydrate_prompt_dispatches(vec![record]);
        }
    }
    assert!(hub.is_cmid_known_in_hub(SESSION, "op-echoed"));
    assert!(!hub.is_cmid_known_in_hub(SESSION, "op-evicted"));
    assert!(!hub.is_delivery_proven_in_hub(SESSION, "op-echoed"));

    assert!(confirmed_on_replay(state, "op-echoed").await);
    assert!(confirmed_on_replay(state, "op-evicted").await);
    assert!(!confirmed_on_replay(state, "op-unechoed").await);
    assert_eq!(
        hub.session_info(SESSION).unwrap().queue_count,
        0,
        "no replay runs again"
    );
}
