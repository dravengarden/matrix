//! A session with an actor starts commands, and goes home and back. The Controller
//! begins as `serve` does, the moves are the real ones, and only the Machine that runs
//! the commands is made up.
use serde_json::json;

use super::sessions::{CODEX, items, moves, nothing_leaves, prepared, run, runs, seeded, shifts};
use super::*;
use crate::server::{
    AppState,
    background_commands::{leased, leased::tests as made_up, reconcile::recover_unsettled_notices},
    claude_safety_tests::login,
    session_actor::deleting,
};
use crate::store::NoticeDeliveryState as Notice;

pub(super) const WAITS: &str = "waits";

/// Why the session does not go there.
pub(super) async fn stays(controller: &HubController, dir: &Path, to: &str) -> Vec<String> {
    let moves = moves(controller, dir);
    let done = run(&moves, json!({"to": to, "sessions": [MOVED]})).await;
    moves.shutdown().await;
    assert_eq!(done["moved"], json!([]), "{done}");
    let stays = done["stays"].as_object().unwrap();
    stays.keys().cloned().collect()
}

pub(super) async fn queue_is(controller: &HubController, expected: &[&str]) {
    until("the queue is right", async || {
        items(controller)[0] == expected
    })
    .await;
}

/// Neither side lets the session go while a command runs or an end is not settled,
/// and what has ended there does not come again on the other side.
#[test]
fn a_session_goes_home_and_back_between_two_commands() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    let first = process(async {
        let controller = runs(dir, &machine).await;
        let state: &Arc<AppState> = controller.state();
        let host = made_up::Machine::connect(state, made_up::Says::Started);

        // In the Hub, as today.
        let ended = made_up::run_in(state, MOVED, "in the hub").await;
        let why = stays(&controller, dir, "home").await;
        assert!(!why.is_empty() && host.starts() == 1, "{why:?}");
        made_up::stops(state, MOVED, &ended).await;

        shifts(&controller, dir, "home").await;
        let first = made_up::run_in(state, MOVED, "first").await;
        assert_eq!(host.starts(), 2);
        assert_eq!(stays(&controller, dir, "main").await, ["work"]);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
        first
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        let host = made_up::Machine::connect(state, made_up::Says::Started);
        // The Machine says it to the Controller of now.
        made_up::ends(state, &first).await;
        let notice = made_up::notice_of(&first);
        queue_is(&controller, &[WAITS, &notice]).await;
        leased::follow_all(state).await;
        assert_eq!(stays(&controller, dir, "main").await, ["notice"]);
        assert_eq!(host.starts(), 0);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        let _host = made_up::Machine::connect(state, made_up::Says::Started);
        leased::follow_all(state).await;
        queue_is(&controller, &[WAITS, &made_up::notice_of(&first)]).await;
        made_up::reads(state, MOVED, &first).await;
        queue_is(&controller, &[WAITS]).await;
        shifts(&controller, dir, "main").await;
        assert_eq!(items(&controller)[0], [WAITS]);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        let host = made_up::Machine::connect(state, made_up::Says::Started);
        assert!(recover_unsettled_notices(state).await.is_empty());
        nothing_leaves(&machine, 0).await;
        assert_eq!(items(&controller)[0], [WAITS], "it was read already");
        // It goes again, and works there again.
        shifts(&controller, dir, "home").await;
        let second = made_up::run_in(state, MOVED, "second").await;
        assert_eq!(host.starts(), 1);
        made_up::ends(state, &second).await;
        queue_is(&controller, &[WAITS, &made_up::notice_of(&second)]).await;
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// The agent gets the notice and works on it. Until its turn is over the session
/// stays, and then it can go home, also when the agent never repeated the notice.
fn a_sent_notice_keeps_the_session_only_for_its_turn(repeated: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(async {
        let controller = HubController::start(dir, &machine).await;
        let profile = login::sign_in_to_codex(&controller.store()).await;
        for id in [MOVED, OTHER] {
            let signed_in = |meta: &mut crate::core::SessionMeta| {
                meta.provider_account_id = profile.account_id.clone();
                meta.provider_auth_generation = Some(profile.generation);
            };
            controller.add_changed_session(CODEX, id, signed_in).await;
        }
        controller.end(End::Release).await;
    });
    process(prepared(dir, &machine, false));
    process(async {
        let controller = runs(dir, &machine).await;
        let state: &Arc<AppState> = controller.state();
        let _host = made_up::Machine::connect(state, made_up::Says::Started);
        shifts(&controller, dir, "home").await;
        let command = made_up::run_in(state, MOVED, "first").await;
        made_up::ends(state, &command).await;
        let notice = made_up::notice_of(&command);
        assert!(machine.wait_for(1).await, "{}", controller.explain().await);
        assert_eq!(machine.settled().await[0].id, notice);
        assert!(!stays(&controller, dir, "main").await.is_empty());
        let store = controller.store();
        assert_eq!(store.waiting_notices(MOVED).await.unwrap(), [&*notice]);
        let settled = async || {
            until("the notice has its end", async || {
                leased::follow_all(state).await;
                store.waiting_notices(MOVED).await.unwrap().is_empty()
            })
            .await;
        };

        if repeated {
            machine.echo(MOVED, &notice, "the notice");
            // The notice has its end in the Store before the turn is over.
            settled().await;
            let why = stays(&controller, dir, "main").await;
            assert!(why.contains(&"turn".to_owned()), "{why:?}");
        }
        machine.say(MOVED, "answer", "answer");
        machine.finish(MOVED);
        settled().await;
        until("it goes home when the turn is over", async || {
            let moves = moves(&controller, dir);
            let done = run(&moves, json!({"to": "main", "sessions": [MOVED]})).await;
            moves.shutdown().await;
            let mut why = done["stays"].as_object().unwrap().keys();
            let of_the_turn = ["notice", "prompt_in_flight", "turn"];
            assert!(why.all(|one| of_the_turn.contains(&one.as_str())), "{done}");
            done["moved"] == json!([MOVED])
        })
        .await;
        assert!(recover_unsettled_notices(state).await.is_empty());
        nothing_leaves(&machine, 1).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(
            recover_unsettled_notices(controller.state())
                .await
                .is_empty()
        );
        assert!(!controller.hub().is_actor_session(MOVED));
        nothing_leaves(&machine, 1).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

#[test]
fn a_session_goes_home_after_the_turn_of_a_notice() {
    a_sent_notice_keeps_the_session_only_for_its_turn(true);
}

#[test]
fn a_session_goes_home_after_a_notice_that_nobody_can_confirm() {
    a_sent_notice_keeps_the_session_only_for_its_turn(false);
}

/// The owner restores the session while its return is tried. The deletion had been
/// asked for before that, so it stops no command and drops no notice. The restore
/// itself makes a draft of the notice, as of everything that no person sent. The Trash
/// takes no session that works, so here only the Hub puts it there.
#[test]
fn a_deletion_leaves_the_commands_of_a_restored_session() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, hub) = (controller.state(), controller.hub());
        let _host = made_up::Machine::connect(state, made_up::Says::Started);
        shifts(&controller, dir, "home").await;
        let ended = made_up::run_in(state, MOVED, "first").await;
        made_up::ends(state, &ended).await;
        let running = made_up::run_in(state, MOVED, "second").await;
        let notice = made_up::notice_of(&ended);
        queue_is(&controller, &[WAITS, &notice]).await;

        let members = [MOVED.to_owned()];
        let actor = crate::session_folders::FolderActor::local();
        let trashed = |at_ms| {
            hub.trash_items(&actor, &[], &members, at_ms).unwrap();
            hub.session_info(MOVED).unwrap().meta.trashed_at_ms
        };
        let store = controller.store();
        let runs = async || {
            let command = store.background_command(MOVED, &running).await.unwrap();
            !command.unwrap().state.is_terminal()
        };
        let rows = || hub.queue_and_drafts(MOVED, |_| true).unwrap();
        let told = rows().0.pop().unwrap().text;
        let before = trashed(1);
        assert_eq!(before, Some(1));
        hub.restore_items(&actor, &[], &members).unwrap();
        // The actor hears of the restore a little later.
        until("the notice is a draft", async || {
            let (queue, drafts) = rows();
            let drafts = drafts.iter().filter(|draft| draft.text == told);
            (queue.len(), drafts.count()) == (1, 1)
        })
        .await;
        let goes_on = deleting::back(state, MOVED, before, &members).await;
        assert_eq!(goes_on, Ok(false));
        assert!(runs().await && hub.is_actor_session(MOVED));
        assert_eq!(items(&controller)[0], [WAITS]);
        assert_eq!(rows().1.iter().filter(|row| row.text == told).count(), 1);
        let end = async |notice: &str| {
            let row = store.background_command_notice(MOVED, notice).await;
            let row = row.unwrap().unwrap();
            (row.state, row.reason)
        };
        leased::follow_all(state).await;
        // It certainly never left. Its text stays as the draft above.
        let kept = "withdrawn".to_owned();
        assert_eq!(end(&notice).await, (Notice::Unknown, Some(kept)));

        // One that still waits when the session is deleted for good.
        let ended = made_up::run_in(state, MOVED, "third").await;
        made_up::ends(state, &ended).await;
        let notice = made_up::notice_of(&ended);
        queue_is(&controller, &[WAITS, &notice]).await;
        assert_eq!(store.waiting_notices(MOVED).await.unwrap(), [&*notice]);
        let now = trashed(2);
        assert_eq!(now, Some(2));
        let goes_on = deleting::back(state, MOVED, now, &members).await;
        assert_eq!(goes_on, Ok(true));
        assert!(!runs().await && !hub.is_actor_session(MOVED));
        assert!(store.waiting_notices(MOVED).await.unwrap().is_empty());
        let deleted = "session_deleted".to_owned();
        assert_eq!(end(&notice).await, (Notice::Consumed, Some(deleted)));
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}
