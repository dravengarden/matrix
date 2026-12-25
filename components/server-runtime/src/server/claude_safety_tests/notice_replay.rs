//! A notice came back from its worker, the Controller saved that, and the
//! Machine did not hear of it. The return is sent again at the worst moment:
//! the notice has left the queue once more, and its claim is not stored yet.

use std::time::{Duration, Instant};

use super::hub::{Gate, HubController};
use super::machine::Machine;
use super::{Controller as _, End};
use crate::core::QueuedMessage;
use crate::prompt_origin::RequestCaller;

const NOTICE: &str = "call-notice:replayed";

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..1_500 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

/// What the new connection brings.
#[derive(Clone, Copy, PartialEq)]
enum Again {
    Nothing,
    Connection,
    ConnectionAndReturn,
}

struct Scene {
    directory: tempfile::TempDir,
    machine: Machine,
    gate: Gate,
    controller: HubController,
}

impl Scene {
    /// The return is stored, its acknowledgement is lost, and the notice
    /// stands in front of its claim again.
    async fn returned() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let gate = Gate::default();
        let controller = HubController::start_held(directory.path(), &machine, None, &gate).await;
        controller.start_without_gap();
        controller.add_session("claude").await;
        controller.submit("claude", "first", "first").await;
        assert!(machine.wait_for(1).await, "{}", controller.explain().await);
        machine.finish("claude");

        machine.lose_prompts(true);
        crate::server::managed_calls::complete_and_notify(
            &controller.hub(),
            &controller.store(),
            "claude",
            "replayed",
        )
        .await;
        until("the notice is sent", async || {
            machine.lost_prompt().is_some()
        })
        .await;
        machine.lose_prompts(false);
        gate.open(false);
        machine.lose_acks(true);
        let command = machine.lost_prompt().unwrap();
        machine.return_prompt("claude", &command, NOTICE, "from the worker");
        until("the return is acknowledged", async || {
            machine.lost_acks("claude") > 0
        })
        .await;
        let scene = Self {
            directory,
            machine,
            gate,
            controller,
        };
        // The first dispatch, and the one after the return.
        scene.waits_for_its_claim(2).await;
        scene
    }

    /// The same, in a new Controller.
    async fn crashed() -> Self {
        let scene = Self::returned().await;
        scene.machine.hold_events(true);
        scene.controller.end(End::Crash).await;
        let controller =
            HubController::start_held(scene.directory.path(), &scene.machine, None, &scene.gate)
                .await;
        controller.start_without_gap();
        let scene = Self {
            controller,
            ..scene
        };
        scene.waits_for_its_claim(3).await;
        scene
    }

    async fn waits_for_its_claim(&self, dispatches: usize) {
        until("the notice leaves the queue", async || {
            self.gate.left(NOTICE) == dispatches && self.row(NOTICE).is_none()
        })
        .await;
        let store = self.controller.store();
        let notice = store.call_notice_by_parent_completion_id("claude", NOTICE);
        let notice = notice.await.unwrap().unwrap();
        assert!(notice.last_undelivered_key.is_some());
        assert!(notice.dispatch_started_at_ms.is_none());
    }

    async fn connect(&mut self, again: Again) {
        let before = self.machine.lost_acks("claude");
        self.machine.hold_events(false);
        if again == Again::Connection {
            self.machine.forget_events("claude");
        }
        if again != Again::Nothing {
            self.controller.reconnect(&self.machine).await;
        }
        if again == Again::ConnectionAndReturn {
            until("the return is acknowledged again", async || {
                self.machine.lost_acks("claude") > before
            })
            .await;
        }
        self.machine.lose_acks(false);
        self.machine.settled().await;
    }

    fn rows(&self, id: &str) -> Vec<QueuedMessage> {
        let (queue, _) = self
            .controller
            .hub()
            .queue_and_drafts("claude", |_| true)
            .unwrap();
        let mine = queue.into_iter();
        mine.filter(|row| row.cmid.as_deref() == Some(id)).collect()
    }

    fn row(&self, id: &str) -> Option<QueuedMessage> {
        let mut rows = self.rows(id);
        assert!(rows.len() < 2, "{id} is queued once");
        rows.pop()
    }

    fn delivered(&self, id: &str) -> Vec<String> {
        let delivered = self.machine.delivered().into_iter();
        delivered
            .filter(|prompt| prompt.id == id)
            .map(|prompt| prompt.text)
            .collect()
    }

    async fn notice_arrives(&self) {
        until("the notice is delivered", async || {
            !self.delivered(NOTICE).is_empty()
        })
        .await;
    }

    /// While the turn of the notice runs, the owner's prompts stay in the
    /// queue, where they can be changed and withdrawn. They follow after it.
    async fn owner_waits_for_the_turn(&self) {
        self.machine.settled().await;
        let state = self.controller.explain().await;
        assert_eq!(self.delivered(NOTICE).len(), 1, "{state}");
        assert!(self.delivered("owner").is_empty(), "{state}");
        assert_eq!(self.gate.left("owner"), 0, "{state}");
        assert_eq!(self.machine.overlapping(), 0);

        let hub = self.controller.hub();
        let row = self.row("owner").expect("the owner's prompt is queued").id;
        let person = &RequestCaller::Person;
        assert!(hub.edit_queued("claude", &row, "changed".into(), Vec::new(), person));
        assert!(hub.withdraw_queued_by_cmid("claude", "withdrawn"));
        self.machine.finish("claude");
        until("the owner's prompt is delivered", async || {
            !self.delivered("owner").is_empty()
        })
        .await;
        self.machine.finish("claude");
        self.machine.settled().await;
        let state = self.controller.explain().await;
        assert_eq!(self.delivered("owner"), ["changed"], "{state}");
        assert!(self.delivered("withdrawn").is_empty(), "{state}");
        assert_eq!(self.delivered(NOTICE).len(), 1, "{state}");
        assert!(self.row(NOTICE).is_none(), "{state}");
        assert_eq!(self.machine.overlapping(), 0);
        assert_eq!(hub.current_in_flight_epoch("claude"), None, "{state}");
    }

    async fn owner_writes(&self) {
        self.controller.submit("claude", "owner", "owner").await;
        self.controller
            .submit("claude", "withdrawn", "withdrawn")
            .await;
    }
}

#[tokio::test]
async fn a_return_repeated_on_a_new_connection_changes_nothing() {
    let mut scene = Scene::returned().await;
    scene.connect(Again::ConnectionAndReturn).await;
    assert_eq!(scene.gate.left(NOTICE), 2);
    scene.gate.open(true);
    scene.notice_arrives().await;
    scene.owner_writes().await;
    scene.owner_waits_for_the_turn().await;
}

#[tokio::test]
async fn a_return_repeated_after_a_crash_sends_the_notice_once() {
    let mut scene = Scene::crashed().await;
    scene.connect(Again::ConnectionAndReturn).await;
    scene.gate.open(true);
    scene.notice_arrives().await;
    scene.owner_writes().await;
    scene.owner_waits_for_the_turn().await;
}

/// The owner's prompts are queued before the notice is claimed.
async fn an_owner_already_waiting_keeps_waiting(again: Again, heard: bool) {
    let mut scene = Scene::crashed().await;
    let hub = scene.controller.hub();
    let slot = hub.current_in_flight_epoch("claude");
    assert!(slot.is_some());
    scene.connect(again).await;
    assert_eq!(hub.current_in_flight_epoch("claude"), slot, "the same");
    assert_eq!(scene.gate.left(NOTICE), 3, "no second copy");
    assert!(scene.row(NOTICE).is_none(), "nor in the queue");
    scene.owner_writes().await;
    scene.machine.hold_events(!heard);
    scene.gate.open(true);
    scene.notice_arrives().await;
    scene.machine.settled().await;
    if !heard {
        assert!(scene.delivered("owner").is_empty());
        scene.machine.hold_events(false);
        scene.controller.reconnect(&scene.machine).await;
    }
    scene.owner_waits_for_the_turn().await;
}

#[tokio::test]
async fn a_repeated_return_does_not_let_the_owner_overtake_the_notice() {
    an_owner_already_waiting_keeps_waiting(Again::ConnectionAndReturn, true).await;
}

#[tokio::test]
async fn nor_while_nothing_is_heard_of_the_turn() {
    an_owner_already_waiting_keeps_waiting(Again::ConnectionAndReturn, false).await;
}

#[tokio::test]
async fn nor_does_a_new_connection_alone() {
    an_owner_already_waiting_keeps_waiting(Again::Connection, true).await;
}

#[tokio::test]
async fn nor_does_the_crash_alone() {
    an_owner_already_waiting_keeps_waiting(Again::Nothing, true).await;
}

/// The dispatch that the repeated return left alone comes back itself. The notice then
/// waits before its next try, and the owner's prompt goes first.
#[tokio::test]
async fn the_dispatch_left_alone_can_come_back() {
    let mut scene = Scene::crashed().await;
    scene.connect(Again::ConnectionAndReturn).await;
    scene.owner_writes().await;
    let first = scene.machine.lost_prompt();
    scene.machine.lose_prompts(true);
    scene.gate.open(true);
    until("the notice is sent", async || {
        scene.machine.lost_prompt() != first
    })
    .await;
    scene.machine.lose_prompts(false);
    let command = scene.machine.lost_prompt().unwrap();
    let returned = Instant::now();
    scene
        .machine
        .return_prompt("claude", &command, NOTICE, "from the worker");
    // The returned notice waits, and the owner's prompts do not wait for it.
    until("the owner's prompt is delivered", async || {
        !scene.delivered("owner").is_empty()
    })
    .await;
    assert!(scene.delivered(NOTICE).is_empty(), "the notice waits");
    let hub = scene.controller.hub();
    assert!(hub.withdraw_queued_by_cmid("claude", "withdrawn"));
    scene.machine.finish("claude");
    scene.notice_arrives().await;
    assert!(returned.elapsed() >= Duration::from_secs(2), "too early");
    assert_eq!(scene.gate.left(NOTICE), 4, "once more, and only once");
    scene.machine.finish("claude");
    scene.machine.settled().await;
    let state = scene.controller.explain().await;
    assert_eq!(scene.delivered(NOTICE).len(), 1, "{state}");
    assert_eq!(scene.delivered("owner"), ["owner"], "{state}");
    assert!(scene.delivered("withdrawn").is_empty(), "{state}");
    assert!(scene.row(NOTICE).is_none(), "{state}");
    assert_eq!(scene.gate.left("owner"), 1, "{state}");
    assert_eq!(scene.machine.overlapping(), 0);
    assert_eq!(hub.current_in_flight_epoch("claude"), None, "{state}");
}

/// The dispatch that the repeated return left alone fails before it is sent.
#[tokio::test]
async fn the_dispatch_left_alone_can_fail() {
    let mut scene = Scene::crashed().await;
    scene.connect(Again::ConnectionAndReturn).await;
    scene.owner_writes().await;
    scene.controller.disconnect();
    scene.gate.open(true);
    until("the notice is queued again", async || {
        scene.row(NOTICE).is_some()
    })
    .await;
    let hub = scene.controller.hub();
    assert_eq!(hub.current_in_flight_epoch("claude"), None);
    assert!(scene.delivered(NOTICE).is_empty());
    scene.controller.reconnect(&scene.machine).await;
    scene.notice_arrives().await;
    scene.owner_waits_for_the_turn().await;
}
