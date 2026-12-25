//! One session watches a prompt of another one, and each may be in the Hub or with its
//! actor. The Controller is killed after each step. The prompt waits in a paused queue
//! until a person removes it, so nothing is sent.
use serde_json::json;

use super::sessions::{give, items_of, moves, nothing_leaves, prepared, run, runs, seeded};
use super::*;
use crate::{
    matrix_session_rules::session::Command as Rule,
    server::{
        AppState,
        peer_notices::{self, leased, leased::tests::watch_from_before},
    },
};

const WAITS: &str = "waits";
const NOTICE: &str = "session-notice:moved:waits";

/// Why the session does not go there. Empty: it went.
async fn stays(controller: &HubController, dir: &Path, session: &str, to: &str) -> Vec<String> {
    let moves = moves(controller, dir);
    let done = run(&moves, json!({"to": to, "sessions": [session]})).await;
    moves.shutdown().await;
    if done["moved"] == json!([session]) {
        return Vec::new();
    }
    let stays = done["stays"].as_object().unwrap();
    stays.keys().cloned().collect()
}

async fn watches(controller: &HubController) -> usize {
    let all = controller.store().watches_in_main().await.unwrap();
    all.unwrap().len()
}

/// What `serve` starts beside the Controller.
fn recovers(controller: &HubController) -> tokio::task::JoinHandle<()> {
    let state: Arc<AppState> = Arc::clone(controller.state());
    tokio::spawn(peer_notices::recover(state))
}

/// The person takes the watched prompt back.
async fn removes_the_prompt(controller: &HubController) {
    let hub = controller.hub();
    let (queue, _) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
    let id = queue[0].id.clone();
    if hub.is_actor_session(MOVED) {
        give(controller, Rule::RemoveQueued { id }).await;
    } else {
        assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
        hub.remove_queued(MOVED, &id);
    }
}

/// `given_up`: a deletion of the target got that far, and then it was refused.
fn an_end_is_told_once(sender_moves: bool, target_moves: bool, given_up: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        for (session, shifts) in [(OTHER, sender_moves), (MOVED, target_moves)] {
            if shifts {
                assert_eq!(stays(&controller, dir, session, "home").await, [""; 0]);
            }
        }
        assert!(watch_from_before(state, OTHER, MOVED, WAITS).await);
        assert_eq!(watches(&controller).await, 1);
        // Neither goes away from under an open watch, in either direction.
        for (session, shifted) in [(OTHER, sender_moves), (MOVED, target_moves)] {
            let to = if shifted { "main" } else { "home" };
            let why = stays(&controller, dir, session, to).await;
            assert!(!why.is_empty(), "{session} went {to}");
        }
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        let recovery = recovers(&controller);
        until("somebody looks at the prompt", async || {
            state.peer_watches.has_open_watch_for_target(MOVED)
        })
        .await;
        assert_eq!(items_of(&controller, OTHER)[0], [""; 0]);
        if given_up {
            for session in [OTHER, MOVED] {
                assert!(!stays(&controller, dir, session, "main").await.is_empty());
            }
            leased::give_up(state, MOVED).await.unwrap();
            leased::follow_all(state).await;
            assert_eq!(items_of(&controller, OTHER)[0], [""; 0]);
            assert_eq!(watches(&controller).await, 1);
        }
        removes_the_prompt(&controller).await;
        until("the end is told", async || {
            items_of(&controller, OTHER)[0] == [NOTICE]
        })
        .await;
        until("the watch is over", async || {
            watches(&controller).await == 0
        })
        .await;
        recovery.abort();
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let recovery = recovers(&controller);
        leased::follow_all(controller.state()).await;
        nothing_leaves(&machine, 0).await;
        assert_eq!(items_of(&controller, OTHER)[0], [NOTICE]);
        if target_moves {
            assert_eq!(stays(&controller, dir, MOVED, "main").await, [""; 0]);
        }
        if sender_moves {
            // The agent has not read it yet.
            assert_eq!(stays(&controller, dir, OTHER, "main").await, ["notice"]);
        }
        recovery.abort();
        controller.end(End::Release).await;
    });
    gone(dir);
}

#[test]
fn the_hub_watches_the_hub_as_before() {
    an_end_is_told_once(false, false, false);
}

#[test]
fn an_actor_watches_the_hub() {
    an_end_is_told_once(true, false, false);
}

#[test]
fn the_hub_watches_an_actor() {
    an_end_is_told_once(false, true, false);
}

#[test]
fn an_actor_watches_an_actor() {
    an_end_is_told_once(true, true, false);
}

/// It has no lease for the watch any more, and who waits hears the end all the same.
#[test]
fn a_target_whose_deletion_was_refused_is_still_watched() {
    an_end_is_told_once(true, true, true);
}
