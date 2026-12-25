//! The hold of a Claude account goes into the Home ledger and still holds, also one
//! that is taken meanwhile. While the ledger is not there, every account is held.

use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use super::hub::{Gate, Holds, HubController, hold_account};
use super::machine::Machine;
use super::{Controller as _, End};
use crate::account_controls::AccountState;
use crate::actor_ledger::Ledger;
use crate::store::DomainPlace;
use crate::store::account_controls::test_home;
use crate::store::preferences::faults::waiting_at;

const SESSIONS: [&str; 3] = ["claude-0", "claude-1", "claude-2"];
/// Longer than the time between two released sessions.
const RELEASES_OVER: Duration = Duration::from_secs(17);

async fn start(
    directory: &Path,
    machine: &Machine,
    home: std::path::PathBuf,
    ledger: Option<&Ledger>,
) -> HubController {
    let ledger = ledger.cloned();
    let mut gate = Gate::default();
    gate.holds = Some(Holds { home, ledger });
    HubController::start_held(directory, machine, None, &gate).await
}

/// Each session has had one prompt.
async fn in_use(directory: &Path, machine: &Machine) -> HubController {
    let controller = HubController::start(directory, machine).await;
    for session in SESSIONS {
        controller.add_session(session).await;
        controller.submit(session, "first", "first").await;
    }
    reached(&controller, machine, SESSIONS.len()).await;
    machine.finish_all();
    machine.settled().await;
    controller
}

async fn reached(controller: &HubController, machine: &Machine, count: usize) {
    assert!(
        machine.wait_for(count).await,
        "{}",
        controller.explain().await
    );
}

/// Nothing more was sent or started for longer than a release needs.
async fn quiet(machine: &Machine, launches: usize, why: &str) {
    tokio::time::sleep(RELEASES_OVER).await;
    assert_eq!(machine.settled().await.len(), SESSIONS.len(), "{why}");
    assert_eq!(machine.launches(), launches, "{why}: a worker started");
}

/// The waiting messages go out one after the other, each once.
async fn in_turn(controller: &HubController, machine: &Machine) {
    let sent = SESSIONS.len();
    reached(controller, machine, sent + 1).await;
    assert_eq!(machine.settled().await.len(), sent + 1, "one burst");
    reached(controller, machine, 2 * sent).await;
    tokio::time::sleep(RELEASES_OVER).await;
    let delivered = machine.settled().await;
    let mut second: Vec<_> = delivered[sent..]
        .iter()
        .map(|prompt| (&*prompt.id, &*prompt.session))
        .collect();
    second.sort_unstable();
    assert_eq!(second, SESSIONS.map(|session| ("second", session)));
    assert_eq!(machine.overlapping(), 0);
}

/// The account is refused after the move has read the old rows, and before the ledger
/// has them.
async fn refused_during_the_move(controller: &HubController, dir: &Path, ledger: &Ledger) {
    let test = Arc::new(Barrier::new(2));
    let meet = || {
        tokio::task::block_in_place(|| {
            test.wait();
        });
    };
    let (store, ledger, at) = (controller.store(), ledger.clone(), dir.to_owned());
    let moving = async move { test_home::move_out(&store, &ledger, &at).await };
    let moving = waiting_at("before the ledger commit", Arc::clone(&test), moving);
    let moving = tokio::spawn(moving);
    meet();
    let state = Arc::clone(controller.state());
    let refused = tokio::spawn(async move { hold_account(&state, SESSIONS[0]).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!refused.is_finished(), "stored during the move");
    meet();
    moving.await.unwrap().unwrap();
    refused.await.unwrap();
}

/// The hold is still there after the move and a restart, until the owner releases it.
async fn held_until_released(taken_during_the_move: bool) {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let controller = in_use(dir, &machine).await;
    let (store, ledger) = (controller.store(), test_home::open(dir));
    if taken_during_the_move {
        refused_during_the_move(&controller, dir, &ledger).await;
    } else {
        hold_account(controller.state(), SESSIONS[0]).await;
        test_home::move_out(&store, &ledger, dir).await.unwrap();
    }
    assert_eq!(store.holds_place().await, DomainPlace::Home);
    let held = store.account_controls().await.unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].state, AccountState::VerificationRequired);
    for session in SESSIONS {
        controller.submit(session, "second", "second").await;
    }
    let launches = machine.launches();
    quiet(&machine, launches, "sent after the move").await;

    controller.end(End::Release).await;
    let controller = start(dir, &machine, test_home::home(dir), Some(&ledger)).await;
    let launches = machine.launches();
    quiet(&machine, launches, "sent after a restart").await;
    assert_eq!(controller.store().account_controls().await.unwrap(), held);

    controller.release_account().await;
    in_turn(&controller, &machine).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hold_that_moves_holds_until_the_owner_releases_it() {
    held_until_released(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hold_taken_during_the_move_holds_until_the_owner_releases_it() {
    held_until_released(true).await;
}

/// The account is free, but nobody can say so.
#[tokio::test]
async fn without_the_ledger_of_the_holds_nothing_is_sent() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let mut controller = in_use(dir, &machine).await;
    let ledger = test_home::open(dir);
    let store = controller.store();
    test_home::move_out(&store, &ledger, dir).await.unwrap();
    controller.end(End::Release).await;

    let (missing, damaged) = (dir.join("missing"), dir.join("damaged"));
    std::fs::create_dir_all(&missing).unwrap();
    std::fs::create_dir_all(&damaged).unwrap();
    std::fs::write(damaged.join("home.sqlite3"), b"damaged".repeat(1_000)).unwrap();
    for (home, place) in [
        (missing, DomainPlace::Lost),
        (damaged, DomainPlace::Unreadable),
    ] {
        controller = start(dir, &machine, home, None).await;
        assert_eq!(controller.store().holds_place().await, place);
        let launches = machine.launches();
        if place == DomainPlace::Lost {
            for session in SESSIONS {
                controller.submit(session, "second", "second").await;
            }
        }
        quiet(&machine, launches, "sent without the ledger").await;
        controller.end(End::Release).await;
    }

    // With it they go out, in turn and once.
    let controller = start(dir, &machine, test_home::home(dir), Some(&ledger)).await;
    in_turn(&controller, &machine).await;
}
