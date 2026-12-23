//! A session whose transcript cannot be read now: nothing is written or sent for
//! its notices, and they go on once it can be read again.
use super::tests::{TestController, admit_and_complete_call, insert_parent, setup_store};
use super::*;
use crate::agent_model::Event;
use crate::core::Envelope;
use serde_json::json;
use std::collections::HashMap;

const PARENT: &str = "parent";

fn echoed_and_done(cmid: &str) -> [Envelope; 2] {
    let update = json!({"sessionUpdate": "user_message_chunk"});
    let echo = Envelope {
        session_id: PARENT.into(),
        seq: 0,
        cmid: Some(cmid.into()),
        event: Event::Update { update },
    };
    let end = Envelope {
        session_id: PARENT.into(),
        seq: 1,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        },
    };
    [echo, end]
}

async fn notice(store: &Store, cmid: &str) -> CallNoticeDelivery {
    let found = store.call_notice_by_parent_completion_id(PARENT, cmid);
    found.await.unwrap().unwrap()
}

#[tokio::test]
async fn a_delivered_notice_waits_until_its_echo_can_be_read() {
    let (store, root) = setup_store("unreadable-echoed").await;
    insert_parent(&store, PARENT, "exited").await;
    let cmid = format!("{CALL_NOTICE_PREFIX}call");
    // The rows come first, so that no live projection settles the notice.
    let rows = echoed_and_done(&cmid);
    let next = HashMap::from([(PARENT.to_owned(), 2)]);
    store.upsert_event_batch(&rows, &next).await.unwrap();
    admit_and_complete_call(&store, PARENT, "call", 1_000).await;
    let claim = store.begin_call_notice_dispatch(PARENT, &cmid, "earlier", 5_000);
    assert!(matches!(claim.await.unwrap(), DispatchClaim::Claimed(_)));
    let mut ctrl = TestController::start(&store).await;

    store.hide_transcript(PARENT, true).await.unwrap();
    let before = notice(&store, &cmid).await;
    for _ in 0..2 {
        assert!(reconcile_one_notice(&ctrl.hub, &store, before.clone()).await);
        assert_eq!(notice(&store, &cmid).await, before);
    }
    store.hide_transcript(PARENT, false).await.unwrap();
    assert!(!reconcile_one_notice(&ctrl.hub, &store, before).await);
    let after = notice(&store, &cmid).await;
    assert_eq!(after.state, NoticeDeliveryState::Consumed);
    assert!(ctrl.dispatch_rx.try_recv().is_err(), "nothing is sent");
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_notice_that_never_left_is_queued_once_when_the_session_can_be_read() {
    let (store, root) = setup_store("unreadable-unclaimed").await;
    insert_parent(&store, PARENT, "exited").await;
    admit_and_complete_call(&store, PARENT, "call", 1_000).await;
    let cmid = format!("{CALL_NOTICE_PREFIX}call");
    let mut ctrl = TestController::start(&store).await;
    ctrl.hub.set_paused(PARENT, true);
    let queued = || {
        let pending = ctrl.hub.queue_and_drafts(PARENT, |_| true);
        pending.map_or(0, |(rows, _)| rows.len())
    };

    store.hide_transcript(PARENT, true).await.unwrap();
    let before = notice(&store, &cmid).await;
    assert!(reconcile_one_notice(&ctrl.hub, &store, before.clone()).await);
    assert_eq!(notice(&store, &cmid).await, before);
    assert_eq!(queued(), 0);
    store.hide_transcript(PARENT, false).await.unwrap();
    for _ in 0..2 {
        let current = notice(&store, &cmid).await;
        assert!(!reconcile_one_notice(&ctrl.hub, &store, current).await);
        assert_eq!(queued(), 1);
    }
    assert!(
        ctrl.dispatch_rx.try_recv().is_err(),
        "the session is paused"
    );
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}
