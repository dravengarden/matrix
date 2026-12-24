//! Sessions without a worker move like any other: in the Trash, or after their
//! worker crashed.

use super::Controller as _;
use super::live_move::{moved, soon};
use super::moved_session::{MOVED, Scene, owner, until};
use crate::core::Status;
use crate::server::session_trash;
use crate::server::transcript_moves::Outcome;
use crate::store::fixtures::SqliteWriteLatch;
use crate::transcript::import::Pace;

impl Scene {
    async fn trash(&self) {
        let (state, hub) = (self.controller.state(), self.controller.hub());
        let id = [MOVED.to_owned()];
        session_trash::trash(state, &owner(), &[], &id)
            .await
            .unwrap();
        assert!(hub.session_is_trashed(MOVED));
        until("its worker is gone", async || {
            !state.supervisor.has_live_worker(MOVED)
        })
        .await;
        self.taken(MOVED).await;
    }

    fn restore(&self) -> Result<(), String> {
        let state = self.controller.state();
        session_trash::restore(state, &owner(), &[], &[MOVED.to_owned()])
    }

    /// Move it there or back. Nothing may be sent for that.
    async fn moves(&self, home: bool) {
        let before = (self.machine.commands().len(), self.sent().await);
        let (mover, pace) = (self.mover(), Pace::default());
        let outcome = if home {
            mover.to_ledger(MOVED, &pace).await
        } else {
            mover.to_main(MOVED, &pace).await
        };
        assert!(moved(&outcome), "{outcome:?}");
        assert_eq!(self.controller.hub().output_is_in_ledger(MOVED), home);
        let after = (self.machine.commands().len(), self.sent().await);
        assert_eq!(after, before, "nothing is sent");
    }

    /// The main Store has no rows of it any more, so nobody can show them.
    async fn without_old_rows(&self) {
        let store = self.controller.store();
        let path = store.texts("SELECT file FROM pragma_database_list").await;
        let main = crate::actor_ledger::Connection::open(&path[0]).unwrap();
        let gone = main.execute("DELETE FROM events WHERE session_id='moved'", []);
        assert!(gone.unwrap() > 0);
    }
}

#[tokio::test]
async fn a_session_in_the_trash_moves_and_is_restored_from_the_ledger() {
    let mut scene = Scene::ready().await;
    scene.trash().await;
    scene.moves(true).await;
    scene.without_old_rows().await;

    scene = scene.crash().await;
    let hub = scene.controller.hub();
    assert!(hub.session_is_trashed(MOVED) && hub.output_is_in_ledger(MOVED));
    scene.restore().unwrap();
    assert!(!hub.session_is_trashed(MOVED));
    assert_eq!(scene.messages().await, ["hello"]);
    scene.turn("second", 3).await;
    assert_eq!(scene.messages().await, ["hello", "answer to second"]);

    // The way back, from the Trash too.
    scene.trash().await;
    scene.moves(false).await;
    scene = scene.crash().await;
    scene.restore().unwrap();
    until("the main Store has it", async || {
        scene.messages().await == ["hello", "answer to second"]
    })
    .await;
    scene.turn("third", 4).await;
}

#[tokio::test]
async fn a_moved_session_is_deleted_from_the_trash_in_both_databases() {
    let scene = Scene::ready().await;
    scene.trash().await;
    scene.moves(true).await;
    let before = scene.sent().await;
    session_trash::delete_now(scene.controller.state(), MOVED).unwrap();
    scene.goes_for_good(before).await;
}

/// While one of the databases decides, the owner restores or deletes the session.
async fn the_owner_acts_during_the_decision(home: bool, deletes: bool) {
    let scene = Scene::ready().await;
    scene.trash().await;
    if !home {
        scene.moves(true).await;
    }
    let before = scene.sent().await;
    let latch = SqliteWriteLatch::new(if home {
        "transcript::marked"
    } else {
        "transcript::returning"
    });
    let task = {
        let (latch, mover) = (latch.clone(), scene.mover());
        tokio::spawn(async move {
            let pace = Pace::default();
            if home {
                latch.scope(mover.to_ledger(MOVED, &pace)).await
            } else {
                latch.scope(mover.to_main(MOVED, &pace)).await
            }
        })
    };
    soon(latch.reached()).await;
    let state = scene.controller.state();
    if deletes {
        session_trash::delete_now(state, MOVED).unwrap();
    } else {
        scene.restore().unwrap();
    }
    latch.release();
    let outcome = soon(task).await.unwrap();
    assert!(moved(&outcome), "{outcome:?}");
    if deletes {
        scene.goes_for_good(before).await;
        return;
    }
    let hub = scene.controller.hub();
    assert_eq!(hub.output_is_in_ledger(MOVED), home);
    assert!(!hub.session_is_trashed(MOVED) && !hub.output_is_held(MOVED));
    scene.turn("second", 3).await;
    let scene = scene.crash().await;
    let hub = scene.controller.hub();
    assert!(!hub.session_is_trashed(MOVED));
    assert_eq!(hub.output_is_in_ledger(MOVED), home);
    assert_eq!(scene.messages().await, ["hello", "answer to second"]);
}

#[tokio::test]
async fn a_restore_during_the_move_is_not_lost() {
    the_owner_acts_during_the_decision(true, false).await;
}

#[tokio::test]
async fn a_restore_during_the_way_back_is_not_lost() {
    the_owner_acts_during_the_decision(false, false).await;
}

#[tokio::test]
async fn a_deletion_during_the_move_leaves_nothing() {
    the_owner_acts_during_the_decision(true, true).await;
}

#[tokio::test]
async fn a_deletion_during_the_way_back_leaves_nothing() {
    the_owner_acts_during_the_decision(false, true).await;
}

/// Deleted before the move takes it: it stays, and that is no failure.
#[tokio::test]
async fn a_deleted_session_stays() {
    let scene = Scene::ready().await;
    scene.trash().await;
    session_trash::delete_now(scene.controller.state(), MOVED).unwrap();
    let outcome = scene.mover().to_ledger(MOVED, &Pace::default()).await;
    assert_eq!(outcome.unwrap(), Outcome::Waits("no_session"));
}

#[tokio::test]
async fn a_session_whose_worker_crashed_moves_there_and_back() {
    let mut scene = Scene::ready().await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    scene.machine.fail(MOVED, "the process died");
    scene.taken(MOVED).await;
    let crashed = |scene: &Scene| {
        let info = scene.controller.hub().session_info(MOVED).unwrap();
        info.meta.status == Status::Crashed
    };
    until("it has crashed", async || crashed(&scene)).await;
    scene.moves(true).await;
    scene.without_old_rows().await;
    scene = scene.crash().await;
    assert!(crashed(&scene) && scene.controller.hub().output_is_in_ledger(MOVED));
    assert_eq!(scene.messages().await, ["hello"]);
    scene.moves(false).await;
    scene = scene.crash().await;
    assert!(crashed(&scene) && !scene.controller.hub().output_is_in_ledger(MOVED));
    assert_eq!(scene.messages().await, ["hello"]);
    // Its owner goes on with it.
    scene.controller.submit(MOVED, "third", "third").await;
    let why = scene.controller.explain();
    assert!(scene.machine.wait_for(4).await, "{}", why.await);
}
