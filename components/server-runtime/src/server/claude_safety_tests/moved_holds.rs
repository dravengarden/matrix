//! The hold of a Claude account goes into the Home ledger and still holds, also one
//! that is taken meanwhile. While the ledger is not there, every account is held.

use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use super::hub::{Gate, Holds, HubController, hold_account};
use super::machine::Machine;
use super::{Controller as _, End, login};
use crate::account_controls::AccountState;
use crate::actor_ledger::Ledger;
use crate::server::background_commands::{
    CommandError, StartOutcome, StartParams, leased::tests as made_up, start_command,
};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::provider_accounts::controls;
use crate::store::account_controls::test_home;
use crate::store::fixtures;
use crate::store::preferences::faults::waiting_at;
use crate::store::subagents::types::{
    AdmitSubagentStart, AdmitSubagentStartOutcome, SubagentWorkspaceMode,
};
use crate::store::workflows::types::AdmitWorkflowOutcome;
use crate::store::{DomainPlace, Keep};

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
async fn refused_during_the_move(
    controller: &HubController,
    dir: &Path,
    ledger: &Ledger,
    refused: impl Future<Output = ()>,
) {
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
    let mut refused = std::pin::pin!(refused);
    let stored = tokio::time::timeout(Duration::from_millis(500), &mut refused).await;
    assert!(stored.is_err(), "stored during the move");
    meet();
    moving.await.unwrap().unwrap();
    refused.await;
}

/// The hold is still there after the move and a restart, until the owner releases it.
async fn held_until_released(taken_during_the_move: bool) {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let controller = in_use(dir, &machine).await;
    let (store, ledger) = (controller.store(), test_home::open(dir));
    if taken_during_the_move {
        let refused = hold_account(controller.state(), SESSIONS[0]);
        refused_during_the_move(&controller, dir, &ledger, refused).await;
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

/// The main Store comes back from before the move, and says that the account is free. It
/// was held since. A ledger that cannot be read comes first, then one that can and has no
/// holds, then the right one. None of them lets anything go out: the main Store does not
/// know the move, so nobody can tell whether they belong together.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_doubt_about_the_holds_opens_no_account() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let controller = in_use(dir, &machine).await;
    let (store, ledger) = (controller.store(), test_home::open(dir));
    test_home::move_out(&store, &ledger, dir).await.unwrap();
    hold_account(controller.state(), SESSIONS[0]).await;
    for session in SESSIONS {
        controller.submit(session, "second", "second").await;
    }
    controller.end(End::Release).await;
    test_home::forget_the_move(dir);

    let other = dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let file = other.join("home.sqlite3");
    std::fs::write(&file, b"damaged".repeat(1_000)).unwrap();
    for (home, place) in [
        (other.clone(), DomainPlace::Unreadable),
        (other.clone(), DomainPlace::Lost),
        (test_home::home(dir), DomainPlace::Lost),
    ] {
        let controller = start(dir, &machine, home, None).await;
        assert_eq!(controller.store().holds_place().await, place);
        let launches = machine.launches();
        quiet(&machine, launches, "sent in doubt").await;
        assert!(controller.store().account_controls().await.is_err());
        // By the old rows, as a transaction of another domain reads them.
        let host = made_up::Machine::connect(controller.state(), made_up::Says::Started);
        assert_eq!(other_work(&controller, "doubt").await, [false; 3]);
        assert_eq!(host.starts(), 0);
        controller.end(End::Release).await;
        let _ = std::fs::remove_file(&file);
        test_home::empty_ledger(&other);
    }
}

/// A person ends the doubt with the side that does not know of the hold, and then with the
/// other one. Neither lets anything go out, now or after the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_choice_between_two_stores_releases_no_account() {
    for keep in [Keep::Main, Keep::Home] {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let machine = Machine::default();
        let controller = in_use(dir, &machine).await;
        let (store, ledger) = (controller.store(), test_home::open(dir));
        test_home::move_out(&store, &ledger, dir).await.unwrap();
        hold_account(controller.state(), SESSIONS[0]).await;
        for session in SESSIONS {
            controller.submit(session, "second", "second").await;
        }
        controller.end(End::Release).await;
        test_home::forget_the_move(dir);

        let home = test_home::home(dir);
        let controller = start(dir, &machine, home.clone(), Some(&ledger)).await;
        let store = controller.store();
        assert_eq!(store.holds_place().await, DomainPlace::Lost);
        let shown = store.holds_doubt().await.unwrap().unwrap();
        let accept = shown["accept"].as_str().unwrap();
        let accounts = &controller.state().accounts;
        controls::settle_holds(accounts, keep, accept)
            .await
            .unwrap();
        let launches = machine.launches();
        quiet(&machine, launches, "sent after the choice").await;
        controller.end(End::Release).await;

        let controller = start(dir, &machine, home, Some(&ledger)).await;
        let all = controller.store().account_controls().await.unwrap();
        assert!(
            all.iter().all(|one| one.state != AccountState::Ok),
            "{all:?}"
        );
        quiet(&machine, machine.launches(), "sent after the next start").await;
        controller.end(End::Release).await;
    }
}

/// What an account works on besides prompts: a command, a child agent and a workflow.
/// Whether the account may start each of them.
async fn other_work(controller: &HubController, operation: &str) -> [bool; 3] {
    let store = controller.store();
    let account = login::profile(&store).await.account_id;
    let params = StartParams {
        session_id: SESSIONS[0].into(),
        owner_user_id: OWNER_ID.into(),
        provider_account_id: account.as_str().into(),
        target_machine_id: "host-a".into(),
        workspace_root: "/w".into(),
        source_path: None,
        operation_id: operation.into(),
        command: "make".into(),
        cwd: None,
        timeout_seconds: 60,
        expected_clear_generation: None,
    };
    let command = match start_command(controller.state(), params).await {
        Ok(StartOutcome::Running(_)) => true,
        Err(CommandError::Refused { code, .. }) if code == "account_suspended" => false,
        other => panic!("{operation}: {other:?}"),
    };
    let child = AdmitSubagentStart {
        subagent_id: format!("sub-{operation}"),
        parent_session_id: SESSIONS[0].into(),
        child_session_id: format!("child-{operation}"),
        operation_id: operation.into(),
        args_hash: "hash".into(),
        owner_user_id: OWNER_ID.into(),
        provider_account_id: account.as_str().into(),
        runtime_machine_id: login::MACHINE.into(),
        target_machine_id: login::MACHINE.into(),
        type_name: "general".into(),
        role: "reader".into(),
        workspace_mode: SubagentWorkspaceMode::Share,
        model: None,
        enable_write_tools: false,
        enable_mcp_tools: false,
        prompt_preview: "go".into(),
        clear_generation: 0,
        now_ms: 1,
    };
    let child = match store.admit_subagent_start(child).await.unwrap() {
        AdmitSubagentStartOutcome::Admitted(_) => true,
        AdmitSubagentStartOutcome::AccountUnavailable => false,
        other => panic!("{operation}: {other:?}"),
    };
    let mut workflow = fixtures::workflow(&format!("wf-{operation}"), SESSIONS[0], 1);
    workflow.owner_user_id = OWNER_ID.into();
    workflow.provider_account_id = account.as_str().into();
    let workflow = match store.admit_workflow(workflow).await.unwrap() {
        AdmitWorkflowOutcome::Admitted(_) => true,
        AdmitWorkflowOutcome::AccountStopped => false,
        other => panic!("{operation}: {other:?}"),
    };
    [command, child, workflow]
}

/// The row that was left behind says that the account is free. It was held once the
/// move had begun, so nothing starts by the old row, whoever reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_row_left_behind_starts_nothing_for_an_account_that_was_held_since() {
    for held_during_the_move in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let machine = Machine::default();
        let controller = in_use(dir, &machine).await;
        let host = made_up::Machine::connect(controller.state(), made_up::Says::Started);
        // Unlike a verification, this state also stops what is no prompt.
        let suspended = || controller.signal_account(AccountState::Suspended, None);
        suspended().await;
        assert_eq!(other_work(&controller, "held").await, [false; 3]);
        controller.release_account().await;
        assert_eq!(other_work(&controller, "free").await, [true; 3]);
        assert_eq!(host.starts(), 1);

        let (store, ledger) = (controller.store(), test_home::open(dir));
        if held_during_the_move {
            refused_during_the_move(&controller, dir, &ledger, suspended()).await;
        } else {
            test_home::move_out(&store, &ledger, dir).await.unwrap();
            suspended().await;
        }
        assert_eq!(other_work(&controller, "moved").await, [false; 3]);
        assert_eq!(host.starts(), 1, "a command of a held account started");
        controller.end(End::Release).await;

        // The next process has only what is stored.
        let controller = start(dir, &machine, test_home::home(dir), Some(&ledger)).await;
        let host = made_up::Machine::connect(controller.state(), made_up::Says::Started);
        assert_eq!(other_work(&controller, "restarted").await, [false; 3]);
        assert_eq!(host.starts(), 0, "a command of a held account started");
        assert_eq!(machine.settled().await.len(), SESSIONS.len());
        controller.end(End::Release).await;
    }
}
