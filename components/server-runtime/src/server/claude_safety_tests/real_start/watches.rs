//! One session watches a prompt of another one, and each may be in the Hub or with its
//! actor. The Controller is killed after each step. The prompt waits in a paused queue
//! until a person removes it, so nothing is sent.
use serde_json::json;

use super::sessions::{CODEX, give, items_of, moves, nothing_leaves, prepared, run, runs, seeded};
use super::*;
use crate::{
    core::{SessionMeta, settings_keys},
    matrix_session_rules::session::Command as Rule,
    server::{
        claude_safety_tests::login,
        managed_calls::wake_notices_for_machine,
        peer_notices::{
            leased,
            leased::tests::{takes_up_all, watch_from_before},
        },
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
        let controller = serve(dir, &machine, true).await;
        shift_of(&controller, dir, "home", OTHER).await;
        controller.end(End::Release).await;
    });
    gone(dir);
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
        takes_up_all(controller.state()).await;
        assert!(state.peer_watches.has_open_watch_for_target(MOVED));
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
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        takes_up_all(controller.state()).await;
        nothing_leaves(&machine, 0).await;
        assert_eq!(items_of(&controller, OTHER)[0], [NOTICE]);
        if target_moves {
            assert_eq!(stays(&controller, dir, MOVED, "main").await, [""; 0]);
        }
        if sender_moves {
            // The agent has not read it yet. The process before may have ended while the
            // first start for the notice began: nothing left, but until the Machine is
            // compared, a worker still starts for the actor, which counts as a turn.
            let why = stays(&controller, dir, OTHER, "main").await;
            assert!(why == ["notice"] || why == ["notice", "turn"], "{why:?}");
        }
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

/// Between the starts of two sessions of a Claude account, and between the start of the
/// Controller and the first one.
const START_GAP: Duration = Duration::from_secs(15);

fn told(machine: &Machine) -> usize {
    let all = machine.delivered();
    all.iter().filter(|sent| sent.id == NOTICE).count()
}

/// What every connection of the Machine does.
async fn machine_connects(controller: &HubController) {
    let state = controller.state();
    wake_notices_for_machine(&state.hub, state.store.as_ref(), login::MACHINE).await;
}

/// Two sessions that are signed in. The one that waits sleeps, so a notice may wake it.
fn signed_in(dir: &Path, machine: &Machine, claude: bool) {
    process(async {
        let controller = HubController::start(dir, machine).await;
        let profile = login::sign_in_to_codex(&controller.store()).await;
        let named = |meta: &mut SessionMeta| {
            meta.provider_account_id = profile.account_id.clone();
            meta.provider_auth_generation = Some(profile.generation);
        };
        controller.add_changed_session(CODEX, MOVED, named).await;
        if claude {
            controller.add_session(OTHER).await;
        } else {
            controller.add_changed_session(CODEX, OTHER, named).await;
        }
        controller.end(End::Release).await;
    });
    process(prepared(dir, machine, true));
    gone(dir);
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let key = format!("{}{OTHER}", settings_keys::SESSION_HIBERNATED_PREFIX);
    let sleeps = "INSERT INTO settings (key,value,updated_at_ms) VALUES (?,'true',1)
        ON CONFLICT(key) DO UPDATE SET value='true'";
    db.execute(sleeps, [key]).unwrap();
}

/// The Controller is killed when the notice is queued and has not left. The next one
/// sends it when the Machine connects, once, however often that happens and through
/// two more starts. All of it is in the Hub.
fn a_queued_notice_leaves_once(claude: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, claude);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(watch_from_before(controller.state(), OTHER, MOVED, WAITS).await);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        takes_up_all(controller.state()).await;
        // Without its Machine the notice cannot leave.
        controller.disconnect();
        removes_the_prompt(&controller).await;
        until("the end is told", async || {
            items_of(&controller, OTHER)[0] == [NOTICE] && watches(&controller).await == 0
        })
        .await;
        controller.end(End::Crash).await;
    });
    assert_eq!(told(&machine), 0);
    for start in 0..3 {
        gone(dir);
        process(async {
            let began = std::time::Instant::now();
            let controller = runs(dir, &machine).await;
            takes_up_all(controller.state()).await;
            if start == 0 {
                assert_eq!(items_of(&controller, OTHER), [vec![NOTICE], vec![]]);
            }
            machine_connects(&controller).await;
            let left = machine.wait_within(1, Duration::from_secs(90)).await;
            assert!(left, "{}", controller.explain().await);
            if start == 0 {
                let asked = machine.asked_to_start();
                assert_eq!(asked.len(), 1, "{asked:?}");
                let after = asked[0].1.duration_since(began);
                assert!(!claude || after >= START_GAP, "after {after:?}");
                machine.echo(OTHER, NOTICE, "the notice");
                machine.say(OTHER, "answer", "answer");
                machine.finish(OTHER);
                taken(&machine, OTHER).await;
            }
            machine_connects(&controller).await;
            // Longer than a start would wait for its turn.
            let longer = if claude { START_GAP } else { Duration::ZERO };
            tokio::time::sleep(longer + Duration::from_secs(3)).await;
            machine.settled().await;
            assert_eq!(told(&machine), 1, "start {start}");
            assert_eq!(items_of(&controller, OTHER), [[""; 0]; 2]);
            controller.end(End::Crash).await;
        });
    }
}

#[test]
fn a_queued_notice_of_claude_leaves_once_after_a_kill_and_waits_for_its_turn() {
    a_queued_notice_leaves_once(true);
}

#[test]
fn a_queued_notice_of_codex_leaves_once_after_a_kill() {
    a_queued_notice_leaves_once(false);
}
