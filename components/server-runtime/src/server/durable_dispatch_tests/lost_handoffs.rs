//! A handoff of an earlier process whose record outlived it. The transcript
//! decides whether the prompt was delivered, not what of it is in memory.
use super::*;
use crate::core::{Envelope, Event, Status};
use crate::runtime_router::RuntimeRouter;
use crate::server::startup_tasks::lost_handoffs::LostHandoffs;
use crate::store::persisted_in_flight_key;

fn handoff() -> serde_json::Value {
    serde_json::json!({
        "turn_id": "turn", "cmid": "lost", "dispatch_boot_id": "earlier",
        "content": [{"type": "text", "text": "prompt"}],
    })
}

impl Controller {
    /// A stopped session whose transcript has the prompt `id` and `after` rows.
    async fn ended(id: &str, after: u64) -> Self {
        let first = Self::start().await;
        let row = |seq, kind: &str, cmid: Option<&str>| Envelope {
            session_id: SESSION.into(),
            seq,
            cmid: cmid.map(str::to_owned),
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": kind, "content": {"type": "text", "text": "text"},
                }),
            },
        };
        let mut rows = vec![row(0, "user_message_chunk", Some(id))];
        rows.extend((1..=after).map(|seq| row(seq, "agent_message_chunk", None)));
        let next = std::collections::HashMap::from([(SESSION.to_owned(), after + 1)]);
        first.store.upsert_event_batch(&rows, &next).await.unwrap();
        first
            .store
            .update_status(SESSION, Status::Exited)
            .await
            .unwrap();
        first
    }

    /// Start again; the session is cold and has the record.
    async fn cold(self) -> Self {
        let next = self.crash().await;
        let row = serde_json::json!({"command_id": "command", "prompt": handoff()});
        next.hub.set_setting(
            persisted_in_flight_key(SESSION),
            serde_json::json!({ "prompts": [row] }),
        );
        assert!(next.hub.session_is_cold(SESSION));
        next
    }

    /// Look as `serve` does when no worker has the prompt. Whether it is
    /// still open.
    async fn settle(&self) -> bool {
        let mut handoffs = LostHandoffs::default();
        let router = RuntimeRouter::new();
        for _ in 0..50 {
            let store = Some(&self.store);
            if handoffs
                .settle(&self.hub, store, &router, |_| true)
                .await
                .is_none()
            {
                return false;
            }
            self.saved().await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        true
    }

    fn records(&self) -> usize {
        self.hub.lost_handoffs().len()
    }
}

#[tokio::test]
async fn an_echoed_prompt_of_a_cold_session_becomes_no_draft() {
    let controller = Controller::ended("lost", 0).await.cold().await;
    assert_eq!(controller.records(), 1);
    assert!(!controller.settle().await);
    assert!(controller.rows().is_empty());
    let next = controller.crash().await;
    assert_eq!(next.records(), 0);
    assert!(next.rows().is_empty());
}

/// A session with a record is restored with the end of its transcript only.
#[tokio::test]
async fn an_echo_before_the_restored_tail_is_found() {
    let first = Controller::ended("lost", crate::model::HOT_TAIL as u64 + 1).await;
    let saved = first
        .hub
        .admit_durable_in_flight_prompt(SESSION, "command", handoff());
    assert!(saved.unwrap().unwrap().await.unwrap().unwrap());
    let next = first.crash().await;
    assert!(!next.hub.session_is_cold(SESSION));
    assert_eq!(next.records(), 1);
    assert!(!next.settle().await);
    assert!(next.rows().is_empty());
}

#[tokio::test]
async fn a_prompt_the_transcript_does_not_have_becomes_one_draft() {
    let controller = Controller::ended("another", 0).await.cold().await;
    assert!(!controller.settle().await);
    assert_eq!(controller.rows(), ["prompt"]);
    let next = controller.crash().await;
    assert!(!next.settle().await);
    assert_eq!(next.rows(), ["prompt"]);
}

/// Neither delivered nor lost: the record waits until it can be read.
#[tokio::test]
async fn an_unreadable_transcript_keeps_the_record() {
    let controller = Controller::ended("lost", 0).await.cold().await;
    let store = &controller.store;
    store.hide_transcript(SESSION, true).await.unwrap();
    assert!(controller.settle().await);
    assert!(controller.rows().is_empty());
    assert_eq!(controller.records(), 1);
    store.hide_transcript(SESSION, false).await.unwrap();
    assert!(!controller.settle().await);
    assert!(controller.rows().is_empty());
    assert_eq!(controller.records(), 0);
}

/// Somebody looks also long after the start, when a worker of this process ends.
#[tokio::test]
async fn a_prompt_that_a_worker_leaves_later_becomes_one_draft() {
    let controller = Controller::ended("another", 0).await;
    let control = Arc::new(crate::machine_control::MachineControl::new(
        crate::service_identity::ServiceIdentity::fixture(),
    ));
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let task = crate::server::startup_tasks::keep_reconciling(
        &controller.hub,
        Some(&controller.store),
        &control,
        &RuntimeRouter::new(),
        &shutdown,
        Duration::ZERO,
    );
    let mut handoff = handoff();
    handoff["dispatch_boot_id"] = controller.hub.boot_id().into();
    let saved = controller
        .hub
        .admit_durable_in_flight_prompt(SESSION, "command", handoff.clone());
    assert!(saved.unwrap().unwrap().await.unwrap().unwrap());
    let kept = crate::store::InFlightPromptOp::Upsert {
        command_id: "command".into(),
        prompt: handoff,
        update_pending_queue: false,
    };
    (controller.hub).mirror_in_flight_op_memory_only(SESSION, &kept);
    tokio::time::sleep(Duration::from_secs(2)).await;
    // Its worker is there, or has not accepted it.
    controller.hub.worker_left(SESSION, |_| true);
    assert_eq!(controller.records(), 0);
    assert!(controller.rows().is_empty());
    controller.hub.worker_left(SESSION, |_| false);
    for _ in 0..500 {
        if !controller.rows().is_empty() && controller.records() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(controller.rows(), ["prompt"]);
    stop.send(true).unwrap();
    task.await.unwrap();
}

/// The draft answers the cancel, once and not before.
#[tokio::test]
async fn a_cancelled_prompt_without_a_worker_becomes_one_draft() {
    let mut first = Controller::start_with("claude-code").await;
    first.submit("lost");
    let _ = first.dispatched().await;
    let saved = first
        .hub
        .admit_durable_in_flight_prompt(SESSION, "command", handoff());
    assert!(saved.unwrap().unwrap().await.unwrap().unwrap());
    first.cancel("lost");
    let mut next = first.crash().await;
    assert!(next.told().is_empty());
    for restart in 0..2 {
        assert!(!next.settle().await, "restart {restart}");
        assert_eq!(next.rows(), ["prompt"], "restart {restart}");
        assert_eq!(next.told(), [UNCERTAIN], "restart {restart}");
        let noted = next.hub.setting(&cancels());
        assert!(noted.is_none_or(|value| value.is_null()));
        assert!(next.dispatches.try_recv().is_err(), "nothing is sent");
        next = next.crash().await;
    }
}

/// A cancel that comes after the restart is answered with the draft.
#[tokio::test]
async fn a_cancel_after_the_restart_is_answered_once() {
    let controller = Controller::ended("another", 0).await.cold().await;
    controller.cancel("lost");
    assert!(!controller.settle().await);
    assert_eq!(controller.rows(), ["prompt"]);
    let noted = controller.hub.setting(&cancels());
    assert!(noted.is_none_or(|value| value.is_null()));
}

fn cancels() -> String {
    format!(
        "{}{SESSION}",
        crate::core::settings_keys::SESSION_CANCELLED_PROMPTS_PREFIX
    )
}
