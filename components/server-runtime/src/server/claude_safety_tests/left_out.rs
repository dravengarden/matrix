//! Every session is held, because nobody can read the ledger. The Supervisor
//! refuses each launch then. That is no failure of a worker: nothing may try
//! again by itself, and no prompt counts as sent.
use std::time::Duration;

use super::hub::{Gate, HubController};
use super::machine::Machine;
use super::moved_session::until;
use super::{Controller as _, End};
use crate::core::Status;
use crate::prompt_origin::RequestCaller;
use crate::server::session_maintenance;

const REASON: &str = "there is no ledger";
/// A prompt of an exited session, of a crashed one, and the first one of a
/// session that takes over from another, which starts its worker on another way.
const SESSIONS: [&str; 3] = ["exited", "crashed", "takes-over"];
/// Has a wait, but nothing in its queue.
const WAITS: &str = "waits";
/// The loops of the Controller have several rounds in this time.
const ROUNDS: Duration = Duration::from_secs(6);

fn wait_of(controller: &HubController, session: &str) -> Option<serde_json::Value> {
    let prefix = crate::core::settings_keys::SESSION_RESOURCE_WAIT_PREFIX;
    let hub = controller.hub();
    let wait = hub.setting(&format!("{prefix}{session}"));
    wait.filter(|wait| !wait.is_null())
}

fn statuses(controller: &HubController) -> Vec<Option<Status>> {
    let hub = controller.hub();
    SESSIONS.map(|session| hub.status(session)).to_vec()
}

/// The prompts are in the queue once, and nothing reached the Machine.
async fn nothing_happened(controller: &HubController, machine: &Machine, gate: &Gate, when: &str) {
    let why = format!("{when}: {}", controller.explain().await);
    for session in SESSIONS {
        assert_eq!(gate.left(session), 1, "{session} left again, {why}");
        assert_eq!(controller.seen(session, session), (1, 0, 0), "{why}");
        assert_eq!(wait_of(controller, session), None, "{session}, {why}");
    }
    let left = gate.all_left();
    assert_eq!(left.len(), SESSIONS.len(), "{left:?}, {why}");
    assert!(wait_of(controller, WAITS).is_some(), "{why}");
    assert_eq!(machine.delivered(), [], "{why}");
    assert!(machine.asked_to_start().is_empty(), "{why}");
    assert_eq!(machine.launches(), 0, "{why}");
}

#[tokio::test]
async fn a_refused_launch_is_not_a_failed_worker() {
    let directory = tempfile::tempdir().unwrap();
    let (machine, gate) = (Machine::default(), Gate::default());
    gate.open(false);
    let mut controller = HubController::start_held(directory.path(), &machine, None, &gate).await;
    let hub = controller.hub();
    for session in SESSIONS.into_iter().chain([WAITS]) {
        controller.add_session(session).await;
    }
    let first = serde_json::json!({
        "revision": 1, "applied_revision": 1,
        "injection": {"cmid": "takes-over", "sources": []},
    });
    let key = crate::session_context::key("takes-over");
    hub.load_settings(vec![(key, first)]);
    let ended = "agent subprocess exited mid-session".to_owned();
    hub.set_status("crashed", Status::Crashed, Some(ended));

    // They have left the queue when every session becomes held. A real start
    // holds them before anything can leave.
    for session in SESSIONS {
        controller.submit(session, session, session).await;
        hub.drain_now(session, &RequestCaller::Person);
        until("it leaves", async || gate.left(session) == 1).await;
    }
    let before = statuses(&controller);
    hub.hold_every_session(REASON.into());
    session_maintenance::wait(&hub, WAITS, "waiting for memory");
    gate.open(true);
    for session in SESSIONS {
        let back = async || controller.seen(session, session).0 == 1;
        until("it comes back", back).await;
    }
    tokio::time::sleep(ROUNDS).await;
    nothing_happened(&controller, &machine, &gate, "refused").await;
    assert_eq!(statuses(&controller), before);

    // Timers, a new connection of the Machine, and whoever starts a worker.
    let due = chrono::Utc::now().timestamp_millis() + 500;
    for session in SESSIONS {
        controller.set_timers(session, due).await;
    }
    controller.reconnect(&machine).await;
    let supervisor = &controller.state().supervisor;
    for session in SESSIONS {
        let refused = Err(REASON.to_owned());
        assert_eq!(supervisor.reload_session(session, false), refused);
        assert_eq!(supervisor.reset_session(session), refused);
        assert_eq!(supervisor.recycle_session(session), refused);
        assert_eq!(supervisor.wake_for_queued_prompt(session), refused);
        hub.context_state_changed(session);
        hub.set_paused(session, false);
        hub.drain_now(session, &RequestCaller::Person);
    }
    tokio::time::sleep(ROUNDS).await;
    nothing_happened(&controller, &machine, &gate, "asked again").await;
    assert_eq!(statuses(&controller), before);
    drop(hub);
    controller.end(End::Release).await;

    // Nobody took the prompt for one that was sent: it still goes out, once.
    let controller = HubController::start(directory.path(), &machine).await;
    let hub = controller.hub();
    assert!(hub.ensure_resident("exited", "test").await.unwrap());
    hub.drain_now("exited", &RequestCaller::Person);
    let sent = || {
        let delivered = machine.delivered();
        let same = delivered.iter().filter(|prompt| prompt.id == "exited");
        same.count()
    };
    until("it goes out", async || sent() == 1).await;
    machine.settled().await;
    assert_eq!(sent(), 1);
    controller.end(End::Crash).await;
}
