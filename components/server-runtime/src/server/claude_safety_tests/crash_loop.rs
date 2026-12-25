//! A Controller that crashes again and again (`crash_brake`): after two crashes
//! within ten minutes nothing that waits reaches Claude until it has run for a
//! while. Stops that somebody asked for hold nothing back.
use std::path::Path;
use std::time::Duration;

use super::hub::{Gate, HubController};
use super::machine::Machine;
use super::{Controller, End};
use crate::core::wait_reason::CRASH_LOOP;
use crate::model::ResourceWaitKind;
use crate::server::provider_accounts::controls::{Starts, Uptime};

const SESSIONS: [&str; 5] = ["claude-0", "claude-1", "claude-2", "claude-3", "claude-4"];
/// Longer than the time between two starts of an account, shorter than two.
const ONE_START: Duration = Duration::from_secs(18);
/// Between two starts, less what a busy host may lose.
const APART: Duration = Duration::from_secs(14);
/// Longer than any case here.
const LONG: Duration = Duration::from_secs(600);

fn uptime(boot: &str, seconds: u64) -> Uptime {
    Uptime {
        boot: Some(boot.into()),
        ms: seconds * 1_000,
    }
}

/// A process that starts at `now` and has to run for `run` to end a loop.
async fn start(directory: &Path, machine: &Machine, now: Uptime, run: Duration) -> HubController {
    let gate = Gate::recording(Starts::begin_at(directory, &now, run));
    HubController::start_held(directory, machine, None, &gate).await
}

/// Every session has a wakeup that is overdue at the next start.
async fn with_overdue_wakeups(directory: &Path, machine: &Machine) -> HubController {
    let controller = start(directory, machine, uptime("a", 0), LONG).await;
    for session in SESSIONS {
        controller.add_session(session).await;
        controller.store_overdue_wakeup(session, "wakeup").await;
    }
    controller
}

fn shows_the_loop(controller: &HubController, session: &str) -> bool {
    let meta = controller.hub().session_info(session).unwrap().meta;
    meta.resource_wait.as_deref() == Some(CRASH_LOOP)
        && meta.resource_wait_kind == Some(ResourceWaitKind::Transient)
}

async fn until_shown(controller: &HubController, session: &str) {
    // Overdue wakeups fire one after another.
    for _ in 0..900 {
        if shows_the_loop(controller, session) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{session}: {}", controller.explain().await);
}

/// Without the brake each of these processes starts one more session.
#[tokio::test]
async fn a_loop_of_five_crashes_starts_no_more_than_the_first_one_may() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let mut controller = with_overdue_wakeups(directory, &machine).await;
    for crash in 1..=5 {
        controller.end(End::Crash).await;
        let now = uptime("a", crash * 20);
        controller = start(directory, &machine, now, LONG).await;
        tokio::time::sleep(ONE_START).await;
        let sent = machine.settled().await.len();
        assert_eq!(sent, 1, "crash {crash}: {}", controller.explain().await);
        assert_eq!(machine.launches(), 1, "crash {crash}");
    }

    // The runs of automations wait as well.
    let run = controller.start_run_in_turn("asess_run");
    assert!(tokio::time::timeout(ONE_START, run).await.is_err());

    // One worker runs. What a person sends there goes out, and a prompt that
    // nobody asked for does not.
    let running = machine.delivered()[0].session.clone();
    machine.finish(&running);
    let asleep = SESSIONS.into_iter().find(|id| *id != running).unwrap();
    until_shown(&controller, asleep).await;
    controller.submit(&running, "typed", "typed").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    assert_eq!(machine.delivered()[1].text, "typed");
    machine.finish(&running);
    let id = "__wake__again".to_owned();
    let hub = controller.hub();
    let _ = hub.submit_automatic(&running, "again".into(), id, "schedule");
    until_shown(&controller, &running).await;

    // A session made now waits for nothing, as after every start.
    controller.add_session("new").await;
    controller.submit("new", "new", "new").await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    tokio::time::sleep(ONE_START).await;
    assert_eq!(machine.settled().await.len(), 3);
    assert_eq!(machine.launches(), 2);
}

/// Everything leaves once when the process has run long enough, in turn.
#[tokio::test]
async fn what_waited_during_a_loop_leaves_once_and_in_turn_afterwards() {
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = start(directory, &machine, uptime("a", 0), LONG).await;
    for session in ["typed", "woken", "older"] {
        controller.add_session(session).await;
    }
    controller.store_overdue_wakeup("woken", "wakeup").await;
    controller.store_overdue_wakeup("older", "wakeup").await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    controller.end(End::Crash).await;

    let from = std::time::Instant::now();
    let controller = start(directory, &machine, uptime("a", 2), run).await;
    controller.submit("typed", "typed", "typed").await;
    for session in ["typed", "woken", "older"] {
        until_shown(&controller, session).await;
    }
    assert_eq!(controller.seen("typed", "typed").0, 1, "it is kept");
    let left = (from + run).saturating_duration_since(std::time::Instant::now());
    tokio::time::sleep(left).await;
    assert!(machine.delivered().is_empty() && machine.launches() == 0);

    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    let starts = machine.asked_to_start();
    let first = starts[0].1.duration_since(from);
    assert!(first >= run + APART, "{first:?}");
    for two in starts.windows(2) {
        assert!(two[1].1 - two[0].1 >= APART, "{starts:?}");
    }
    tokio::time::sleep(ONE_START).await;
    let mut sent: Vec<_> = (machine.settled().await.into_iter())
        .map(|sent| sent.session)
        .collect();
    sent.sort();
    assert_eq!(sent, ["older", "typed", "woken"]);
    assert!(!shows_the_loop(&controller, "typed"));
}

/// Releases, restarts by the operator and orderly reboots: each process goes on
/// with the next session, as before.
#[tokio::test]
async fn planned_restarts_hold_nothing_back() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let mut controller = with_overdue_wakeups(directory, &machine).await;
    let restarts = [(End::Release, "a"), (End::Cut, "a"), (End::Release, "b")];
    for (sent, (how, boot)) in (1..).zip(restarts) {
        controller.end(how).await;
        controller = start(directory, &machine, uptime(boot, sent), LONG).await;
        assert!(
            machine.wait_for(usize::try_from(sent).unwrap()).await,
            "{how:?}: {}",
            controller.explain().await
        );
        assert!(!SESSIONS.iter().any(|id| shows_the_loop(&controller, id)));
    }
}

/// The time of day goes back by a year between two processes: the sessions seem
/// to be made later than the process that has to hold them.
#[tokio::test]
async fn a_clock_that_goes_back_does_not_release_the_brake() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = with_overdue_wakeups(directory, &machine).await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    let later = "UPDATE sessions SET created_at_ms = created_at_ms + 31536000000";
    controller.store().execute_for_test(later).await.unwrap();
    controller.end(End::Crash).await;

    let controller = start(directory, &machine, uptime("a", 2), LONG).await;
    let meta = controller.hub().session_info(SESSIONS[0]).unwrap().meta;
    let now = chrono::Utc::now().timestamp_millis();
    assert!(meta.created_at_ms.unwrap() > now, "made in the future");
    tokio::time::sleep(ONE_START).await;
    assert!(machine.settled().await.is_empty());
    for session in SESSIONS {
        until_shown(&controller, session).await;
    }
}
