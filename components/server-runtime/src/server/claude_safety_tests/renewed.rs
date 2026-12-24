//! What Antigravity sessions do more than others, with the transcript in the
//! ledger: they get a new context after some idle time, and a message can go
//! ahead of the queue.

use std::time::Duration;

use super::Controller as _;
use super::live_move::moved;
use super::moved_session::{MOVED, Scene, until};
use crate::core::FrontSubmitOutcome;
use crate::prompt_origin::RequestCaller;
use crate::transcript::import::Pace;

const NATIVE: &str = "native-moved";
const MARKERS: &str = "SELECT session_id, CAST(seq AS TEXT) FROM core_transcript_rows
     WHERE update_kind='context_rolled_over'";
/// The main Store does not forget the old context.
const BROKEN: &str = "CREATE TRIGGER broken BEFORE UPDATE OF agent_session_id ON sessions
     WHEN NEW.id='moved' AND NEW.agent_session_id IS NULL
     BEGIN SELECT RAISE(ABORT,'broken'); END";

impl Scene {
    /// Its transcript is in the ledger, after a turn of the live worker.
    async fn in_ledger() -> Self {
        let scene = Self::ready().await;
        let outcome = scene.mover().to_ledger(MOVED, &Pace::default()).await;
        assert!(moved(&outcome), "{outcome:?}");
        scene
    }

    fn native(&self) -> Option<String> {
        let info = self.controller.hub().session_info(MOVED).unwrap();
        info.meta.agent_session_id
    }

    async fn stored_native(&self) -> String {
        let stored = "SELECT coalesce(agent_session_id,'') FROM sessions WHERE id='moved'";
        self.controller.store().texts(stored).await.concat()
    }

    /// What `before_dispatch` does with a session that was idle for long.
    /// `broken` comes into the main Store just before. Returns how many prompts
    /// were sent until then.
    async fn renew(&self, broken: &str) -> usize {
        let (state, hub) = (self.controller.state(), self.controller.hub());
        // The context is stored with the first prompt that the agent took.
        let before = self.machine.settled().await.len();
        self.controller.submit(MOVED, "asked", "asked").await;
        assert!(self.machine.wait_for(before + 1).await);
        self.machine.echo(MOVED, "asked", "asked");
        self.machine.finish(MOVED);
        until("the turn ends", async || {
            self.machine.unread(MOVED) == 0 && hub.handover_refusal(MOVED).is_none()
        })
        .await;
        until("its context is stored", async || {
            self.stored_native().await == NATIVE
        })
        .await;
        let epoch = hub.rollover_policy_epoch();
        let supervisor = &state.supervisor;
        let sleeps =
            supervisor.hibernate_idle_session(MOVED, Duration::ZERO, None, epoch, None, |_| true);
        sleeps.unwrap();
        until("it sleeps", async || {
            supervisor.is_dormant_for_renewal(MOVED) && self.machine.unread(MOVED) == 0
        })
        .await;
        self.controller
            .store()
            .execute_for_test(broken)
            .await
            .unwrap();
        let next = hub.last_event_seq(MOVED).unwrap() + 1;
        assert!(supervisor.forget_dormant_context(MOVED, NATIVE, (next, 1, 1)));
        until("the marker is stored", async || {
            self.home.pairs(MARKERS) == [(MOVED.to_owned(), next.to_string())]
        })
        .await;
        before + 1
    }

    /// One more prompt, which starts a worker. Returns the context that it asks
    /// for. Nothing was sent before.
    async fn wakes_with(&self) -> Option<String> {
        let before = self.machine.settled().await.len();
        self.controller.submit(MOVED, "second", "second").await;
        let why = self.controller.explain();
        assert!(self.machine.wait_for(before + 1).await, "{}", why.await);
        assert_eq!(self.machine.settled().await.len(), before + 1);
        self.machine.launched(MOVED).unwrap().agent_session_id
    }
}

#[tokio::test]
async fn a_renewed_context_stays_forgotten() {
    let scene = Scene::in_ledger().await;
    let sent = scene.renew("SELECT 1").await;
    assert_eq!(scene.native(), None);
    let stored = "SELECT coalesce(agent_session_id,'-') FROM sessions WHERE id='moved'";
    let store = scene.controller.store();
    until("it is forgotten", async || {
        store.texts(stored).await == ["-"]
    })
    .await;

    let scene = scene.crash().await;
    assert_eq!(scene.machine.settled().await.len(), sent, "nothing is sent");
    assert_eq!(scene.native(), None);
    assert_eq!(scene.wakes_with().await, None);
    // Unlike a Clear, it keeps the rows.
    assert_eq!(scene.messages().await, ["hello"]);
}

/// The marker is in one database and the context in the other. A crash between
/// them goes on with the old context.
#[tokio::test]
async fn a_crash_after_the_marker_goes_on_with_the_old_context() {
    let scene = Scene::in_ledger().await;
    let sent = scene.renew(BROKEN).await;
    assert_eq!(scene.native(), None);
    assert_eq!(scene.stored_native().await, NATIVE);

    let scene = scene.crash().await;
    let store = scene.controller.store();
    store.execute_for_test("DROP TRIGGER broken").await.unwrap();
    assert_eq!(scene.machine.settled().await.len(), sent, "nothing is sent");
    assert_eq!(scene.native().as_deref(), Some(NATIVE));
    assert_eq!(scene.home.pairs(MARKERS).len(), 1);
    assert_eq!(scene.wakes_with().await.as_deref(), Some(NATIVE));
    assert_eq!(scene.messages().await, ["hello"]);
}

#[tokio::test]
async fn a_message_that_goes_ahead_of_the_queue_is_sent_once() {
    let scene = Scene::in_ledger().await;
    let (machine, hub) = (&scene.machine, scene.controller.hub());
    let before = machine.settled().await.len();
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(machine.wait_for(before + 1).await);
    scene.controller.submit(MOVED, "later", "later").await;
    hub.set_wrap_up_steering(MOVED, true);
    let ahead = |hub: &crate::core::Hub| {
        let (text, id) = ("ahead".to_owned(), Some("ahead".to_owned()));
        hub.front_submit_with_outcome(MOVED, text, Vec::new(), id, &RequestCaller::Person)
    };
    assert_eq!(ahead(&hub), FrontSubmitOutcome::QueuedFront);
    assert_eq!(ahead(&hub), FrontSubmitOutcome::Duplicate);
    let barrier = hub.store_barrier().unwrap();
    assert!(barrier.await.unwrap().unwrap());

    let scene = scene.crash().await;
    let (machine, hub) = (&scene.machine, scene.controller.hub());
    assert_eq!(ahead(&hub), FrontSubmitOutcome::Duplicate);
    assert_eq!(machine.settled().await.len(), before + 1);
    for count in [before + 2, before + 3] {
        machine.finish(MOVED);
        let why = scene.controller.explain();
        assert!(machine.wait_for(count).await, "{}", why.await);
    }
    machine.finish(MOVED);
    let sent: Vec<_> = machine.settled().await.split_off(before);
    let sent: Vec<_> = sent.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(sent, ["second", "ahead", "later"]);
}
