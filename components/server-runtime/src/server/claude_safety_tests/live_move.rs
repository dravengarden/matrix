//! A session moves into the ledger while a whole Controller serves it, with its
//! worker on a fake Machine.

use std::sync::Arc;
use std::time::Duration;

use super::Controller as _;
use super::moved_session::{FAILS, MOVED, OTHER, Scene, WORKS, until};
use crate::server::transcript_moves::{Mover, Outcome};
use crate::store::fixtures::SqliteWriteLatch;

impl Scene {
    fn mover(&self) -> Mover {
        let state = self.controller.state();
        Mover {
            store: self.controller.store(),
            hub: self.controller.hub(),
            machines: Arc::clone(&state.runtime_router),
            ledger: self.home.ledger.clone(),
            gate: self.home.gate(),
        }
    }

    async fn turn(&self, id: &str, count: usize) {
        self.controller.submit(MOVED, id, id).await;
        let why = self.controller.explain();
        assert!(self.machine.wait_for(count).await, "{}", why.await);
        self.machine.say(MOVED, id, &format!("answer to {id}"));
        self.machine.finish(MOVED);
        self.taken(MOVED).await;
        let hub = self.controller.hub();
        until("the turn ends", async || {
            hub.handover_refusal(MOVED).is_none()
        })
        .await;
    }
}

fn moved(outcome: &anyhow::Result<Outcome>) -> bool {
    matches!(outcome, Ok(Outcome::Moved { .. }))
}

#[tokio::test]
async fn a_session_moves_between_two_turns_of_its_worker() {
    let mut scene = Scene::with(false).await;
    scene.turn("second", 3).await;
    let (launches, connections) = (scene.machine.launches(), scene.machine.connections());
    let commands = scene.machine.commands().len();
    let outcome = scene.mover().to_ledger(MOVED).await;
    assert!(moved(&outcome), "{outcome:?}");
    let hub = scene.controller.hub();
    assert!(hub.output_is_in_ledger(MOVED) && !hub.output_is_in_ledger(OTHER));
    assert_eq!(scene.machine.commands().len(), commands, "nothing is sent");
    let again = scene.mover().to_ledger(MOVED).await.unwrap();
    assert_eq!(again, Outcome::Already);

    // The same worker goes on, and the ledger alone decides what it has.
    scene.mode(FAILS);
    scene.machine.say(MOVED, "late", "after the move");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(scene.machine.unread(MOVED), 1);
    scene.mode(WORKS);
    scene.taken(MOVED).await;
    scene.turn("third", 4).await;
    assert_eq!(scene.machine.launches(), launches);
    assert_eq!(scene.machine.connections(), connections);

    let said = ["answer to second", "after the move", "answer to third"];
    assert_eq!(scene.messages().await, said);
    scene = scene.crash().await;
    assert!(scene.controller.hub().output_is_in_ledger(MOVED));
    scene.turn("fourth", 5).await;
    assert_eq!(scene.messages().await.len(), 4);
    for prompt in ["second", "third", "fourth"] {
        assert_eq!(scene.said(prompt).await, 1, "{prompt}");
    }
    assert_eq!(scene.machine.settled().await.len(), 5);
    assert_eq!(scene.machine.launches(), launches);
}

/// What the owner and the worker do while the ledger decides waits for its
/// answer, and is then stored once.
async fn during_the_decision(moves: bool) {
    let scene = Scene::with(false).await;
    let latch = SqliteWriteLatch::new("transcript::marked");
    if !moves {
        latch.panic_on_release();
    }
    let mover = scene.mover();
    let task = {
        let latch = latch.clone();
        tokio::spawn(async move { latch.scope(mover.to_ledger(MOVED)).await })
    };
    latch.reached().await;
    scene.machine.say(MOVED, "during", "said meanwhile");
    scene
        .controller
        .submit(OTHER, "beside", "for the other one")
        .await;
    assert!(scene.machine.wait_for(3).await, "the other session goes on");
    scene.machine.finish(OTHER);
    scene.taken(OTHER).await;
    assert_eq!(scene.machine.unread(MOVED), 1);
    let submitted = scene.controller.submit(MOVED, "owner", "from the owner");
    tokio::join!(submitted, async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        latch.release();
    });
    if moves {
        let outcome = task.await.unwrap();
        assert!(moved(&outcome), "{outcome:?}");
        scene.taken(MOVED).await;
        let why = scene.controller.explain();
        assert!(scene.machine.wait_for(4).await, "{}", why.await);
        assert_eq!(scene.messages().await, ["said meanwhile"]);
    } else {
        assert!(task.await.unwrap_err().is_panic());
        let hub = scene.controller.hub();
        until("nobody knows, so it is held", async || {
            hub.output_is_held(MOVED)
        })
        .await;
        assert_eq!(scene.machine.settled().await.len(), 3, "nothing leaves");
        // The ledger never got the commit, and the main Store goes on.
        let scene = scene.crash().await;
        assert!(!scene.controller.hub().output_is_in_ledger(MOVED));
        scene.taken(MOVED).await;
        assert_eq!(scene.messages().await, ["said meanwhile"]);
        assert!(scene.machine.settled().await.len() <= 4);
    }
}

#[tokio::test]
async fn what_happens_during_the_decision_waits_for_it() {
    during_the_decision(true).await;
}

#[tokio::test]
async fn an_unknown_decision_holds_the_session_until_a_start() {
    during_the_decision(false).await;
}

/// The commit is there, and the Controller stops before it says so.
#[tokio::test]
async fn a_crash_right_after_the_decision_starts_with_the_ledger() {
    let mut scene = Scene::with(false).await;
    let latch = SqliteWriteLatch::new("transcript::sealed");
    let mover = scene.mover();
    let task = {
        let latch = latch.clone();
        tokio::spawn(async move { latch.scope(mover.to_ledger(MOVED)).await })
    };
    latch.reached().await;
    scene.machine.say(MOVED, "during", "said meanwhile");
    scene = scene.crash().await;
    task.abort();
    assert!(scene.controller.hub().output_is_in_ledger(MOVED));
    scene.taken(MOVED).await;
    assert_eq!(scene.messages().await, ["said meanwhile"]);
    scene.turn("second", 3).await;
    assert_eq!(scene.machine.settled().await.len(), 3);
    assert_eq!(scene.machine.launches(), 2);
}

#[tokio::test]
async fn a_session_that_works_or_whose_machine_is_away_stays() {
    let mut scene = Scene::with(false).await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    let hub = scene.controller.hub();
    let outcome = scene.mover().to_ledger(MOVED).await.unwrap();
    assert_eq!(outcome, Outcome::Waits("busy"));
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    until("the turn ends", async || {
        hub.handover_refusal(MOVED).is_none()
    })
    .await;
    scene.controller.disconnect();
    let outcome = scene.mover().to_ledger(MOVED).await.unwrap();
    assert!(matches!(outcome, Outcome::Waits(_)), "{outcome:?}");
    assert!(!hub.output_is_in_ledger(MOVED) && !hub.output_is_held(MOVED));
    scene.controller.reconnect(&scene.machine).await;
    until("it moves", async || {
        moved(&scene.mover().to_ledger(MOVED).await)
    })
    .await;
    scene.turn("third", 4).await;
    assert_eq!(scene.machine.settled().await.len(), 4);
}
