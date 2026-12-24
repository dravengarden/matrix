//! The Controller stops after a Clear was stored and before it has replaced the
//! worker, which still has the cleared conversation.
use std::path::Path;
use std::time::Duration;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};
use crate::account_controls::AccountState;
use crate::agent_model::Status;
use crate::server::client_commands;

/// Longer than the time between two starts of one account.
const LONGER_THAN_A_TURN: Duration = Duration::from_secs(25);
const PI: Option<&str> = Some("matrix-pi-openai");

async fn cleared(
    directory: &Path,
    machine: &Machine,
    sessions: &[&str],
    of: Option<&str>,
) -> HubController {
    stopped_after_a_clear(directory, machine, sessions, of).await;
    HubController::start(directory, machine).await
}

/// Every session had one turn and was cleared, then the Controller stopped.
pub(super) async fn stopped_after_a_clear(
    directory: &Path,
    machine: &Machine,
    sessions: &[&str],
    of: Option<&str>,
) {
    let before = HubController::start(directory, machine).await;
    before.start_without_gap();
    for (n, session) in sessions.iter().enumerate() {
        match of {
            Some(provider) => before.add_session_of(provider, session).await,
            None => before.add_session(session).await,
        }
        before.submit(session, session, "first").await;
        assert!(machine.wait_for(n + 1).await, "{}", before.explain().await);
        machine.finish(session);
    }
    machine.settled().await;
    machine.lose_resets(true);
    for session in sessions {
        let clear = client_commands::reset_session_command(before.state(), (*session).to_owned());
        assert!(clear.is_break());
    }
    // The Clears are stored, and the new workers were asked for.
    for session in sessions {
        let asked = async || {
            while !machine
                .commands()
                .iter()
                .any(|one| one.starts_with("stop_session") && one.contains(session))
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let asked = tokio::time::timeout(Duration::from_secs(60), asked());
        assert!(asked.await.is_ok(), "{:?}", machine.commands());
    }
    before.end(End::Crash).await;
    machine.lose_resets(false);
}

/// Every session runs in the folder that it was made for, as without Git, where
/// no workspace of its own is prepared. No Controller runs.
pub(super) async fn on_its_source_root(directory: &Path) {
    let url = format!("sqlite://{}", directory.join("matrix.sqlite").display());
    let store = crate::store::Store::connect(&url, directory.join("artifacts"));
    let store = store.await.unwrap();
    let moved = "UPDATE sessions SET origin = 'web', workspace_id = 'project', \
                 workspace_source_path = cwd";
    store.execute_for_test(moved).await.unwrap();
}

fn ids(machine: &Machine) -> Vec<String> {
    machine.delivered().into_iter().map(|one| one.id).collect()
}

async fn the_next_prompt_replaces_the_worker(of: Option<&str>) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = cleared(directory.path(), &machine, &["one"], of).await;
    let launches = machine.launches();
    controller.state().supervisor.open("one").unwrap();
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(machine.launches(), launches, "nothing starts by itself");
    assert_eq!(ids(&machine), ["one"]);

    controller.submit("one", "next", "next").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    assert_eq!(machine.launches(), launches + 1);
    machine.finish("one");
    controller.submit("one", "last", "last").await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    machine.settled().await;
    assert_eq!(ids(&machine), ["one", "next", "last"], "each one once");
    assert_eq!(machine.launches(), launches + 1, "one start for the Clear");
    assert_eq!(machine.overlapping(), 0);
}

#[tokio::test]
async fn the_next_prompt_replaces_a_claude_worker_once() {
    the_next_prompt_replaces_the_worker(None).await;
}

#[tokio::test]
async fn the_next_prompt_replaces_another_worker_once() {
    the_next_prompt_replaces_the_worker(PI).await;
}

/// The new worker is not there yet when the workspace is looked at once more.
/// The prompt waits for it, and is neither lost nor a reason for another start.
#[tokio::test]
async fn the_next_prompt_replaces_the_worker_in_a_folder_without_git() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    stopped_after_a_clear(directory.path(), &machine, &["one"], PI).await;
    on_its_source_root(directory.path()).await;
    let controller = HubController::start(directory.path(), &machine).await;
    let info = controller.hub().session_info("one").unwrap();
    assert!(info.meta.on_workspace_source_root());
    let launches = machine.launches();
    controller.submit("one", "next", "next").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.settled().await;
    assert_eq!(ids(&machine), ["one", "next"], "once");
    assert_eq!(machine.launches(), launches + 1, "one start");
    assert_eq!(machine.overlapping(), 0);
}

#[tokio::test]
async fn the_replacement_waits_for_the_hold_of_the_account() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = cleared(directory.path(), &machine, &["one"], None).await;
    let launches = machine.launches();
    controller
        .signal_account(AccountState::Suspended, None)
        .await;
    controller.submit("one", "next", "next").await;
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(machine.launches(), launches, "started while held");
    assert_eq!(ids(&machine), ["one"]);
    controller.release_account().await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.settled().await;
    assert_eq!(ids(&machine), ["one", "next"]);
    assert_eq!(machine.launches(), launches + 1);
}

/// Prompts that come at once start their workers one after the other.
#[tokio::test]
async fn replacements_of_one_account_start_in_turn() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let sessions = ["one", "two", "three"];
    let controller = cleared(directory.path(), &machine, &sessions, None).await;
    let launches = machine.launches();
    for session in sessions {
        controller
            .submit(session, &format!("next-{session}"), "next")
            .await;
    }
    for sent in 1..=3 {
        let arrived = machine.wait_for(3 + sent).await;
        assert!(arrived, "{}", controller.explain().await);
        assert_eq!(machine.settled().await.len(), 3 + sent, "one burst");
        assert!(machine.launches() <= launches + sent + 1);
    }
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(machine.launches(), launches + 3);
    assert_eq!(machine.delivered().len(), 6, "each one once");
}

/// The new worker may have the prompt, and then the Controller stops again.
#[tokio::test]
async fn an_uncertain_prompt_after_the_replacement_is_not_repeated() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = cleared(directory.path(), &machine, &["one"], None).await;
    machine.lose_prompts(true);
    controller.submit("one", "next", "next").await;
    let sent = async {
        while machine.lost_prompt().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let sent = tokio::time::timeout(Duration::from_secs(60), sent).await;
    assert!(sent.is_ok(), "{}", controller.explain().await);
    controller.end(End::Crash).await;
    machine.lose_prompts(false);
    let launches = machine.launches();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.settle_handoffs(false).await;
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(ids(&machine), ["one"], "sent again by itself");
    assert_eq!(machine.launches(), launches);
}

/// No worker starts any more. One prompt asks for one, and not in a loop.
#[tokio::test]
async fn a_replacement_that_the_machine_loses_is_not_repeated() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = cleared(directory.path(), &machine, &["one"], None).await;
    let resets = || {
        let sent = machine.commands();
        let resets = sent.iter().filter(|one| one.starts_with("stop_session"));
        resets.count()
    };
    let before = resets();
    machine.lose_resets(true);
    controller.submit("one", "next", "next").await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(resets(), before + 1, "{}", controller.explain().await);
    assert_eq!(ids(&machine), ["one"]);
    let status = controller.hub().session_info("one").unwrap().meta.status;
    assert_ne!(status, Status::Busy);
}
