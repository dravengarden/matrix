//! The app sees a message as queued when it is stored, with the real writer.
use super::*;
use crate::core::{CommandOutcome, NOT_STORED, Outbound};

fn again(controller: &Controller, text: &str) -> PromptAdmission {
    let id = Some(text.to_owned());
    controller
        .hub
        .submit(SESSION, text.into(), vec![], id, PERSON)
}

#[tokio::test]
async fn a_removed_message_stays_removed_after_a_restart() {
    let mut first = Controller::start().await;
    first.submit("running");
    let _held = first.dispatched().await;
    first.submit("removed");
    first.submit("kept");
    first.stored().await;
    assert_eq!(first.rows(), ["removed", "kept"]);
    let (queue, _) = first.hub.queue_and_drafts(SESSION, |_| true).unwrap();
    assert!(first.hub.remove_queued(SESSION, &queue[0].id));

    let next = first.crash().await;
    assert_eq!(next.rows(), ["running", "kept"]);
    // The client did not hear that they had arrived.
    for text in ["removed", "kept"] {
        assert_eq!(again(&next, text), PromptAdmission::Duplicate);
    }
    assert_eq!(next.rows(), ["running", "kept"]);
}

/// The client was never told that the message had arrived, so it sends it once
/// more, and there is one.
#[tokio::test]
async fn a_message_lost_before_it_was_stored_arrives_with_the_same_id() {
    let mut first = Controller::start().await;
    first.submit("running");
    let _held = first.dispatched().await;
    first.stored().await;
    let Controller {
        store, _artifacts, ..
    } = first;

    // This one stops before its writer does anything.
    let (sink, _unwritten) = StoreSink::channel(1024, Arc::default());
    let hub = Hub::with_store(Some(sink));
    tokio::spawn(hub.show_stored_rows_only());
    restore_hub_from_store(&store, &hub).await.unwrap();
    assert!(matches!(
        hub.submit(SESSION, "lost".into(), vec![], Some("lost".into()), PERSON),
        PromptAdmission::Accepted { .. }
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let (shown, _) = hub.queue_and_drafts(SESSION, |_| true).unwrap();
    assert!(shown.iter().all(|row| row.text != "lost"));
    drop(hub);

    let next = Controller::over(store, _artifacts);
    restore_hub_from_store(&next.store, &next.hub)
        .await
        .unwrap();
    assert_eq!(next.rows(), ["running"]);
    assert!(matches!(
        again(&next, "lost"),
        PromptAdmission::Accepted { .. }
    ));
    assert_eq!(again(&next, "lost"), PromptAdmission::Duplicate);
    next.stored().await;
    assert_eq!(next.rows(), ["running", "lost"]);
}

/// The Store has no such session, so it refuses the row for good.
#[tokio::test]
async fn a_message_that_the_store_refuses_is_told_as_unsent_and_never_leaves() {
    let root = Arc::new(tempfile::tempdir().unwrap());
    let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut meta = crate::store::fixtures::session(SESSION);
    meta.status = Status::Running;
    meta.provider = "codex".into();
    let mut controller = Controller::over(store, root);
    assert!(controller.hub.project_persisted_session(meta));
    let mut live = controller.hub.subscribe();
    controller.submit("refused");
    let refused = async {
        loop {
            let frame = live.recv().await.unwrap();
            if let Outbound::CommandResult {
                cmid,
                outcome,
                message,
                ..
            } = frame.outbound()
            {
                return (cmid.clone(), *outcome, message.clone());
            }
        }
    };
    let refused = tokio::time::timeout(Duration::from_secs(60), refused).await;
    let told = (
        "refused".to_owned(),
        CommandOutcome::Rejected,
        NOT_STORED.to_owned(),
    );
    assert_eq!(refused.expect("the person is told"), told);
    assert!(controller.dispatches.try_recv().is_err());
    assert!(controller.rows().is_empty());
}

/// Output of other sessions keeps coming without a gap in which a batch of the
/// writer would close.
#[tokio::test]
async fn a_message_does_not_wait_for_a_gap_in_the_output_of_others() {
    let mut controller = Controller::start().await;
    let other = crate::store::fixtures::session("other");
    controller.store.insert_session(&other).await.unwrap();
    assert!(controller.hub.project_persisted_session(other));
    controller.submit("running");
    let _held = controller.dispatched().await;
    controller.stored().await;
    let hub = controller.hub.clone();
    let output = tokio::spawn(async move {
        loop {
            let update = serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "more"},
            });
            hub.push("other", Event::Update { update });
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut waits = Vec::new();
    for n in 0..5 {
        let start = std::time::Instant::now();
        controller.submit(&format!("message {n}"));
        while controller.saving() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        waits.push(start.elapsed());
    }
    output.abort();
    waits.sort();
    // A batch of 256 rows, one every 5 ms, takes more than a second.
    assert!(waits[2] < Duration::from_millis(400), "{waits:?}");
}
