//! A session with an actor starts commands, and goes home and back. The Controller
//! begins as `serve` does, the moves are the real ones, and only the Machine that runs
//! the commands is made up.
use serde_json::json;

use super::sessions::{items, moves, nothing_leaves, prepared, run, runs, seeded, shifts};
use super::*;
use crate::server::{
    AppState,
    background_commands::{leased, leased::tests as made_up, reconcile::recover_unsettled_notices},
};

const WAITS: &str = "waits";

/// Why the session does not go there.
async fn stays(controller: &HubController, dir: &Path, to: &str) -> Vec<String> {
    let moves = moves(controller, dir);
    let done = run(&moves, json!({"to": to, "sessions": [MOVED]})).await;
    moves.shutdown().await;
    assert_eq!(done["moved"], json!([]), "{done}");
    let stays = done["stays"].as_object().unwrap();
    stays.keys().cloned().collect()
}

async fn queue_is(controller: &HubController, expected: &[&str]) {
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
