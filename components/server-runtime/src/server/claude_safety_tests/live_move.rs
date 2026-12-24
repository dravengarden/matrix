//! A session moves into the ledger while a whole Controller serves it, with its
//! worker on a fake Machine.

use std::sync::Arc;
use std::time::Duration;

use super::Controller as _;
use super::moved_session::{FAILS, MOVED, OTHER, Scene, WORKS, until};
use crate::core::ActorView;
use crate::server::client_commands;
use crate::server::transcript_moves::{Mover, Outcome, TranscriptMoves};
use crate::store::fixtures::{SqliteWriteLatch, leave_one_connection};
use crate::store::transcript_source::ANTHROPIC;
use crate::transcript::import::{Pace, Unsealed};

impl Scene {
    pub(super) fn mover(&self) -> Mover {
        let state = self.controller.state();
        Mover {
            store: self.controller.store(),
            hub: self.controller.hub(),
            machines: Arc::clone(&state.runtime_router),
            ledger: self.home.ledger.clone(),
            gate: self.home.gate(),
            decide: Duration::from_secs(60),
            longest: parking_lot::Mutex::default(),
        }
    }

    /// The session is in the main Store, and its worker has said something since
    /// the start: "hello". Without that nobody knows where it stands.
    pub(super) async fn ready() -> Self {
        let scene = Self::with(false).await;
        for id in [MOVED, OTHER] {
            scene.machine.say(id, "hello", "hello");
            scene.taken(id).await;
        }
        scene
    }

    pub(super) async fn turn(&self, id: &str, count: usize) {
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
        // Only the output of a moved session is durable once it is taken.
        if !hub.output_is_in_ledger(MOVED) {
            assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        }
    }
}

/// Something else than expected happened if this takes long.
pub(super) async fn soon<T>(wait: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, wait).await.unwrap()
}

pub(super) fn moved(outcome: &anyhow::Result<Outcome>) -> bool {
    matches!(outcome, Ok(Outcome::Moved { .. }))
}

#[tokio::test]
async fn a_session_moves_between_two_turns_of_its_worker() {
    let mut scene = Scene::with(false).await;
    scene.turn("second", 3).await;
    let (launches, connections) = (scene.machine.launches(), scene.machine.connections());
    let commands = scene.machine.commands().len();
    let outcome = scene.mover().to_ledger(MOVED, &Pace::default()).await;
    assert!(moved(&outcome), "{outcome:?}");
    let hub = scene.controller.hub();
    assert!(hub.output_is_in_ledger(MOVED) && !hub.output_is_in_ledger(OTHER));
    assert_eq!(scene.machine.commands().len(), commands, "nothing is sent");
    let again = scene
        .mover()
        .to_ledger(MOVED, &Pace::default())
        .await
        .unwrap();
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
    assert_eq!(scene.machine.settled().await.len(), 5);
    assert_eq!(scene.machine.launches(), launches);
}

/// What the owner and the worker do while the ledger decides waits for its
/// answer, and is then stored once.
async fn during_the_decision(moves: bool) {
    let scene = Scene::ready().await;
    let latch = SqliteWriteLatch::new("transcript::marked");
    if !moves {
        latch.panic_on_release();
    }
    let mover = scene.mover();
    let task = {
        let latch = latch.clone();
        tokio::spawn(async move { latch.scope(mover.to_ledger(MOVED, &Pace::default())).await })
    };
    soon(latch.reached()).await;
    scene
        .controller
        .submit(OTHER, "beside", "for the other one")
        .await;
    assert!(scene.machine.wait_for(3).await, "the other session goes on");
    scene.machine.finish(OTHER);
    scene.taken(OTHER).await;
    // From here on the connection waits too, until the ledger has decided.
    scene.machine.say(MOVED, "during", "said meanwhile");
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
        assert_eq!(scene.messages().await, ["hello", "said meanwhile"]);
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
        let stored = async || scene.messages().await == ["hello", "said meanwhile"];
        until("it is stored", stored).await;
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

/// A ledger that never answers stops the other sessions of the Machine only for
/// a moment, and holds the one that it was asked about.
#[tokio::test]
async fn a_ledger_that_does_not_answer_lets_the_machine_go_on() {
    let scene = Scene::ready().await;
    let latch = SqliteWriteLatch::new("transcript::marked");
    let mover = Mover {
        decide: Duration::from_secs(1),
        ..scene.mover()
    };
    let task = {
        let latch = latch.clone();
        tokio::spawn(async move { latch.scope(mover.to_ledger(MOVED, &Pace::default())).await })
    };
    soon(latch.reached()).await;
    scene.machine.say(MOVED, "during", "said meanwhile");
    let unknown = task.await.unwrap().unwrap_err();
    assert!(matches!(unknown.downcast_ref(), Some(Unsealed::Unknown(_))));
    let hub = scene.controller.hub();
    assert!(hub.output_is_held(MOVED));
    scene.controller.submit(OTHER, "beside", "beside").await;
    assert!(scene.machine.wait_for(3).await, "the other session goes on");
    scene.machine.finish(OTHER);
    scene.taken(OTHER).await;
    assert_eq!(scene.machine.unread(MOVED), 1);

    let scene = scene.crash().await;
    let hub = scene.controller.hub();
    assert!(!hub.output_is_in_ledger(MOVED) && !hub.output_is_held(MOVED));
    scene.taken(MOVED).await;
    let stored = async || scene.messages().await == ["hello", "said meanwhile"];
    until("it is stored", stored).await;
}

/// The commit is there, and the Controller stops before it says so.
#[tokio::test]
async fn a_crash_right_after_the_decision_starts_with_the_ledger() {
    let mut scene = Scene::ready().await;
    let latch = SqliteWriteLatch::new("transcript::sealed");
    let mover = scene.mover();
    let task = {
        let latch = latch.clone();
        tokio::spawn(async move { latch.scope(mover.to_ledger(MOVED, &Pace::default())).await })
    };
    soon(latch.reached()).await;
    scene.machine.say(MOVED, "during", "said meanwhile");
    scene = scene.crash().await;
    task.abort();
    assert!(scene.controller.hub().output_is_in_ledger(MOVED));
    scene.taken(MOVED).await;
    assert_eq!(scene.messages().await, ["hello", "said meanwhile"]);
    scene.turn("second", 3).await;
    assert_eq!(scene.machine.settled().await.len(), 3);
    assert_eq!(scene.machine.launches(), 2);
}

/// The Hub's own queue is empty then, so only the actor can say it.
#[tokio::test]
async fn a_session_whose_actor_has_a_prompt_or_is_not_read_stays() {
    let scene = Scene::ready().await;
    let hub = scene.controller.hub();
    let sent = scene.machine.settled().await.len();
    let waiting = ActorView {
        queue: vec![Some("waits".to_owned())],
        ..ActorView::default()
    };
    let leaving = ActorView {
        leaving: true,
        ..ActorView::default()
    };
    let busy = [None, Some(waiting), Some(leaving)];
    let mover = scene.mover();
    for there in [false, true] {
        for view in &busy {
            hub.show_actor(MOVED, view.clone());
            let outcome = if there {
                mover.to_main(MOVED, &Pace::default()).await
            } else {
                mover.to_ledger(MOVED, &Pace::default()).await
            };
            assert_eq!(outcome.unwrap(), Outcome::Waits("busy"), "{view:?}");
            assert_eq!(hub.output_is_in_ledger(MOVED), there);
        }
        hub.show_actor(MOVED, Some(ActorView::default()));
        if !there {
            let outcome = mover.to_ledger(MOVED, &Pace::default()).await;
            assert!(moved(&outcome), "{outcome:?}");
        }
    }
    let outcome = mover.to_main(MOVED, &Pace::default()).await;
    assert!(moved(&outcome), "{outcome:?}");
    assert_eq!(scene.machine.settled().await.len(), sent, "nothing is sent");
}

#[tokio::test]
async fn a_session_that_works_or_whose_machine_is_away_stays() {
    let mut scene = Scene::with(false).await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    let hub = scene.controller.hub();
    let outcome = scene
        .mover()
        .to_ledger(MOVED, &Pace::default())
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Waits("busy"));
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    until("the turn ends", async || {
        hub.handover_refusal(MOVED).is_none()
    })
    .await;
    scene.controller.disconnect();
    let outcome = scene
        .mover()
        .to_ledger(MOVED, &Pace::default())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Waits(_)), "{outcome:?}");
    assert!(!hub.output_is_in_ledger(MOVED) && !hub.output_is_held(MOVED));
    scene.controller.reconnect(&scene.machine).await;
    let outcome = scene.mover().to_ledger(MOVED, &Pace::default()).await;
    assert!(moved(&outcome), "{outcome:?}");
    scene.turn("third", 4).await;
    assert_eq!(scene.machine.settled().await.len(), 4);
}

#[tokio::test]
async fn a_session_comes_back_between_two_turns_of_its_worker() {
    let mut scene = Scene::with(true).await;
    scene.turn("second", 3).await;
    let (launches, connections) = (scene.machine.launches(), scene.machine.connections());
    let commands = scene.machine.commands().len();
    let pace = Pace::default();
    let outcome = scene.mover().to_main(MOVED, &pace).await;
    assert!(moved(&outcome), "{outcome:?}");
    let hub = scene.controller.hub();
    assert!(!hub.output_is_in_ledger(MOVED) && !hub.output_is_held(MOVED));
    assert_eq!(scene.machine.commands().len(), commands, "nothing is sent");
    let again = scene.mover().to_main(MOVED, &pace).await.unwrap();
    assert_eq!(again, Outcome::Already);

    // The ledger no longer matters to it.
    scene.mode(FAILS);
    scene.machine.say(MOVED, "late", "after the return");
    scene.taken(MOVED).await;
    scene.turn("third", 4).await;
    let said = ["answer to second", "after the return", "answer to third"];
    // The main Store has a row some time after the Machine heard that it is taken.
    until("all is stored", async || scene.messages().await == said).await;
    scene = scene.crash().await;
    assert!(!scene.controller.hub().output_is_in_ledger(MOVED));
    assert_eq!(scene.messages().await, said);
    scene.turn("fourth", 5).await;

    // And once more there and back, with a turn in between.
    scene.mode(WORKS);
    assert!(moved(&scene.mover().to_ledger(MOVED, &pace).await));
    scene.turn("fifth", 6).await;
    assert!(moved(&scene.mover().to_main(MOVED, &pace).await));
    scene.turn("sixth", 7).await;
    until("the last answer is stored", async || {
        let last = scene.messages().await.pop();
        last.as_deref() == Some("answer to sixth")
    })
    .await;
    for prompt in ["second", "third", "fourth", "fifth", "sixth"] {
        let answer = format!("answer to {prompt}");
        let said = scene.messages().await;
        assert_eq!(said.iter().filter(|one| **one == answer).count(), 1);
    }
    assert_eq!(scene.machine.settled().await.len(), 7);
    assert_eq!(scene.machine.launches(), launches);
    assert_eq!(scene.machine.connections(), connections + 1, "the crash");
}

/// Whatever holds one connection of the main Store and waits for a second one
/// would wait here until it fails.
#[tokio::test]
async fn a_move_the_changes_after_it_and_the_way_back_need_one_connection() {
    let scene = Scene::ready().await;
    let (hub, store) = (scene.controller.hub(), scene.controller.store());
    let taken = leave_one_connection(&store).await;
    let (mover, pace) = (scene.mover(), Pace::default());
    assert!(moved(&soon(mover.to_ledger(MOVED, &pace)).await));
    soon(scene.turn("second", 3)).await;
    assert!(moved(&soon(mover.to_main(MOVED, &pace)).await));
    assert!(moved(&soon(mover.to_ledger(MOVED, &pace)).await));

    let state = scene.controller.state();
    let clear = client_commands::reset_session_command(state, MOVED.to_owned());
    assert!(clear.is_break());
    until("the ledger has cleared it", async || {
        !hub.clear_pending(MOVED) && store.pending_clear(MOVED).await.unwrap().is_none()
    })
    .await;
    soon(scene.turn("third", 4)).await;
    assert!(moved(&soon(mover.to_main(MOVED, &pace)).await));
    until("the rest is stored", async || {
        scene.messages().await == ["answer to third"]
    })
    .await;
    drop(taken);
    assert!(!hub.output_is_in_ledger(MOVED) && !hub.output_is_held(MOVED));
}

/// The way back does not touch a running turn. It leaves the session behind, names
/// it, and the same command brings it back after the turn.
#[tokio::test]
async fn a_session_comes_back_only_after_the_running_turn_of_its_worker() {
    let mut scene = Scene::with(true).await;
    let hub = scene.controller.hub();
    let moves = TranscriptMoves::with(scene.mover(), None);
    ended(&moves).await;
    let back = || serde_json::json!({"to": "main", "sessions": [MOVED]});
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    scene.machine.say(MOVED, "a", "first half");
    scene.taken(MOVED).await;
    let (launches, commands) = (scene.machine.launches(), scene.machine.commands().len());
    let request = serde_json::from_value(back()).unwrap();
    moves.start(request).await.unwrap();
    let status = ended(&moves).await;
    let left = serde_json::json!([{"session_id": MOVED, "reason": "busy"}]);
    assert_eq!(status["run"]["left"], left, "{status}");
    assert_eq!(status["run"]["ended"], "done", "{status}");
    assert!(hub.output_is_in_ledger(MOVED) && !hub.output_is_held(MOVED));
    assert_eq!(scene.machine.commands().len(), commands, "nothing is sent");

    scene.machine.say(MOVED, "b", "second half");
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    until("the turn ends", async || {
        hub.handover_refusal(MOVED).is_none()
    })
    .await;
    let request = serde_json::from_value(back()).unwrap();
    moves.start(request).await.unwrap();
    let status = ended(&moves).await;
    assert_eq!(status["run"]["moved"], 1, "{status}");
    assert_eq!(status["run"]["left"], serde_json::json!([]), "{status}");
    assert!(!hub.output_is_in_ledger(MOVED));
    moves.shutdown().await;

    // Its worker is still the same, and the main Store has all of it for good.
    scene.turn("third", 4).await;
    let said = ["first half", "second half", "answer to third"];
    until("all is stored", async || scene.messages().await == said).await;
    assert_eq!(scene.machine.launches(), launches);
    scene = scene.crash().await;
    assert!(!scene.controller.hub().output_is_in_ledger(MOVED));
    assert_eq!(scene.messages().await, said);
    assert_eq!(scene.machine.settled().await.len(), 4);
}

/// The process stops, or its task does, on each side of the commit in which the
/// ledger gives the session up.
#[tokio::test]
async fn a_return_that_stops_half_way_is_decided_at_the_next_start() {
    for (cut, back) in [
        ("transcript::returning", false),
        ("transcript::returned", true),
    ] {
        let scene = Scene::with(true).await;
        let latch = SqliteWriteLatch::new(cut);
        latch.panic_on_release();
        let mover = scene.mover();
        let task = {
            let latch = latch.clone();
            tokio::spawn(async move {
                let pace = Pace::default();
                latch.scope(mover.to_main(MOVED, &pace)).await
            })
        };
        soon(latch.reached()).await;
        scene.machine.say(MOVED, "during", "said meanwhile");
        latch.release();
        assert!(task.await.unwrap_err().is_panic());
        let hub = scene.controller.hub();
        until("nobody knows, so it is held", async || {
            hub.output_is_held(MOVED)
        })
        .await;
        assert_eq!(scene.machine.unread(MOVED), 1, "{cut}");

        let scene = scene.crash().await;
        assert_eq!(scene.controller.hub().output_is_in_ledger(MOVED), !back);
        scene.taken(MOVED).await;
        let stored = async || scene.messages().await == ["said meanwhile"];
        until("it is stored", stored).await;
        scene.turn("second", 3).await;
        assert_eq!(scene.machine.settled().await.len(), 3);
        assert_eq!(scene.machine.launches(), 2);
    }
}

pub(super) async fn ended(moves: &TranscriptMoves) -> serde_json::Value {
    until("the run ends", async || {
        moves.status().await.unwrap()["running"] == false
    })
    .await;
    moves.status().await.unwrap()
}

#[tokio::test]
async fn a_run_moves_as_many_as_asked_and_takes_them_back() {
    let scene = Scene::ready().await;
    let hub = scene.controller.hub();
    let moves = TranscriptMoves::with(scene.mover(), None);
    let ask = |request| serde_json::from_value(request).unwrap();
    let status = ended(&moves).await;
    assert_eq!(
        (&status["may_move"], &status["run"]),
        (&true.into(), &().into())
    );
    for wrong in [
        serde_json::json!({"to": "home"}),
        serde_json::json!({"to": "home", "count": 1, "sessions": [MOVED]}),
    ] {
        assert!(moves.start(ask(wrong)).await.is_err());
    }

    let one = ask(serde_json::json!({"to": "home", "count": 1}));
    moves.start(one).await.unwrap();
    let second = ask(serde_json::json!({"to": "home", "count": 1}));
    assert!(moves.start(second).await.is_err(), "one run at a time");
    let status = ended(&moves).await;
    assert_eq!(status["run"]["ended"], "done", "{status}");
    assert_eq!(
        (&status["run"]["moved"], &status["in_home"]),
        (&1.into(), &1.into()),
        "{status}"
    );
    assert!(status["run"]["gated_ms"]["max"].is_number());
    let there = [MOVED, OTHER].map(|id| hub.output_is_in_ledger(id));
    assert_eq!(there.iter().filter(|there| **there).count(), 1);

    let all = ask(serde_json::json!({"to": "home", "sessions": [MOVED, OTHER]}));
    moves.start(all).await.unwrap();
    let status = ended(&moves).await;
    assert_eq!(
        (&status["run"]["moved"], &status["run"]["already"]),
        (&1.into(), &1.into()),
        "{status}"
    );

    // A session that works stays, and is no failure.
    scene.controller.submit(OTHER, "works", "works").await;
    assert!(scene.machine.wait_for(3).await);
    let back = ask(serde_json::json!({"to": "main", "count": 5}));
    moves.start(back).await.unwrap();
    let status = ended(&moves).await;
    assert_eq!(status["run"]["waits"]["busy"], 1, "{status}");
    let left = serde_json::json!([{"session_id": OTHER, "reason": "busy"}]);
    assert_eq!(status["run"]["left"], left, "{status}");
    assert_eq!(
        (&status["run"]["moved"], &status["in_home"]),
        (&1.into(), &1.into()),
        "{status}"
    );
    let copies = scene.home.ledger.read(crate::transcript::import::copies);
    assert_eq!(copies.unwrap(), Vec::<String>::new());

    // Stopped at once, it moves nothing more, and later nothing starts.
    let back = ask(serde_json::json!({"to": "home", "sessions": [MOVED]}));
    moves.start(back).await.unwrap();
    moves.stop();
    let status = ended(&moves).await;
    assert_eq!(status["run"]["ended"], "stopped", "{status}");
    assert!(!hub.output_is_in_ledger(MOVED));
    moves.shutdown().await;
    let late = ask(serde_json::json!({"to": "home", "count": 1}));
    assert!(moves.start(late).await.is_err());
}

/// A request that names a session on an Anthropic account does nothing at all, and
/// one that names none leaves it out.
#[tokio::test]
async fn sessions_on_anthropic_accounts_are_refused_by_name() {
    let scene = Scene::ready().await;
    let hub = scene.controller.hub();
    let sent = scene.machine.settled().await.len();
    let moves = TranscriptMoves::with(scene.mover(), None);
    let ask = |request| serde_json::from_value(request).unwrap();
    ended(&moves).await;
    for provider in ANTHROPIC {
        let set = format!("UPDATE sessions SET provider='{provider}' WHERE id='{OTHER}'");
        let store = scene.controller.store();
        store.execute_for_test(&set).await.unwrap();
        let both = ask(serde_json::json!({"to": "home", "sessions": [MOVED, OTHER]}));
        let refused = moves.start(both).await.unwrap_err().to_string();
        assert!(refused.contains("transcript_stays") && refused.contains(provider));
        assert_eq!(
            moves.status().await.unwrap()["run"],
            serde_json::Value::Null
        );
        let alone = scene.mover().to_ledger(OTHER, &Pace::default()).await;
        assert!(alone.unwrap_err().to_string().contains(provider));
    }
    let any = ask(serde_json::json!({"to": "home", "count": 5}));
    moves.start(any).await.unwrap();
    let status = ended(&moves).await;
    assert_eq!(status["run"]["moved"], 1, "{status}");
    assert_eq!(status["run"]["failed"], 0, "{status}");
    assert!(hub.output_is_in_ledger(MOVED) && !hub.output_is_in_ledger(OTHER));
    assert_eq!(scene.machine.settled().await.len(), sent, "nothing is sent");
}

/// The run ends by itself after one long pause, or one without an answer, and
/// leaves the next session alone.
async fn one_long_pause(decide: Duration, ended_as: &str) {
    let scene = Scene::ready().await;
    let latch = SqliteWriteLatch::new("transcript::marked");
    let mover = Mover {
        decide,
        ..scene.mover()
    };
    let moves = TranscriptMoves::with(mover, None);
    ended(&moves).await;
    let ask = serde_json::json!({"to": "home", "sessions": [MOVED, OTHER]});
    let ask = serde_json::from_value(ask).unwrap();
    latch.scope(moves.start(ask)).await.unwrap();
    soon(latch.reached()).await;
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    latch.release();
    let status = ended(&moves).await;
    assert_eq!(status["run"]["ended"], ended_as, "{status}");
    assert!(status["run"]["longest_gate_ms"].as_u64().unwrap() >= 1_000);
    let hub = scene.controller.hub();
    assert!(!hub.output_is_in_ledger(OTHER));
    assert_eq!(hub.output_is_held(MOVED), ended_as == "unknown_outcome");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(moves.status().await.unwrap()["running"], false);
    assert!(!hub.output_is_in_ledger(OTHER), "never by itself");
    if ended_as == "slow_gate" {
        // A person goes on with it.
        let ask = serde_json::json!({"to": "home", "count": 1});
        moves
            .start(serde_json::from_value(ask).unwrap())
            .await
            .unwrap();
        assert_eq!(ended(&moves).await["run"]["moved"], 1);
        assert!(hub.output_is_in_ledger(OTHER));
    }
}

#[tokio::test]
async fn a_run_ends_after_one_long_pause() {
    one_long_pause(Duration::from_secs(60), "slow_gate").await;
}

#[tokio::test]
async fn a_run_ends_after_one_move_without_an_answer() {
    one_long_pause(Duration::from_secs(1), "unknown_outcome").await;
}

/// How long the worker waits when the largest transcript moves. Run it alone:
/// `just test-rust-filter -E 'test(the_time_at_the_gate)' --run-ignored all --no-capture`
#[tokio::test]
#[ignore = "a measurement with 68 MB"]
async fn the_time_at_the_gate() {
    let scene = Scene::with(false).await.filled(17_000, 4_000).await;
    // Until its next event nobody knows where a worker stands after a start.
    let outcome = scene.mover().to_ledger(MOVED, &Pace::default()).await;
    assert_eq!(outcome.unwrap(), Outcome::Waits("worker_position_unknown"));
    scene.turn("first here", 3).await;
    let (pace, mut there, mut back) = (Pace::default(), Vec::new(), Vec::new());
    for round in 0..30 {
        let outcome = scene.mover().to_ledger(MOVED, &pace).await.unwrap();
        let Outcome::Moved { gated, rows } = outcome else {
            panic!("{outcome:?}");
        };
        assert!(rows > 17_000);
        there.push(gated);
        scene
            .turn(&format!("in the ledger {round}"), 4 + 2 * round)
            .await;
        let outcome = scene.mover().to_main(MOVED, &pace).await.unwrap();
        let Outcome::Moved { gated, .. } = outcome else {
            panic!("{outcome:?}");
        };
        back.push(gated);
        scene
            .turn(&format!("in the main Store {round}"), 5 + 2 * round)
            .await;
    }
    for (name, mut times) in [("to the ledger", there), ("back", back)] {
        times.sort_unstable();
        let last = times.len() - 1;
        println!(
            "{name}: p50 {:?} p99 {:?} max {:?}",
            times[last / 2],
            times[last * 99 / 100],
            times[last]
        );
    }
}
