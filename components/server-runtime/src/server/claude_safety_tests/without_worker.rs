//! A Machine that comes back without the worker of a running turn. Nothing leaves
//! until a person sends it.
use std::path::Path;
use std::time::Duration;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End, login};
use crate::acp::AgentCommand;
use crate::core::{ABSENT_WORKER_DETAIL, Status};
use crate::prompt_origin::RequestCaller;
use crate::server::client_commands::force_push_queued;
use crate::server::startup_tasks::absent_workers::AbsentWorkers;

const LIMIT: Duration = Duration::from_secs(3);
/// A Machine that has been connected for long.
const LONG: Duration = Duration::from_secs(600);
const PROVIDERS: [&str; 2] = ["claude-code", "codex"];

/// Look once; `connected` is for how long the Machine is said to be.
pub(super) fn look(
    workers: &mut AbsentWorkers,
    controller: &HubController,
    connected: Duration,
) -> usize {
    let state = controller.state();
    let connected = |_: &str| Some(connected);
    (workers.look(&state.hub, &state.runtime_router, connected)).len()
}

pub(super) fn cancels(machine: &Machine) -> usize {
    let commands = machine.commands();
    let cancels = commands
        .iter()
        .filter(|one| one.to_lowercase().contains("cancel"));
    cancels.count()
}

pub(super) async fn until(controller: &HubController, session: &str, status: Status) {
    for _ in 0..1_500 {
        if controller.hub().status(session) == Some(status) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never {status:?}\n{}", controller.explain().await);
}

/// The worker has the prompt "a"; "b" and a wakeup wait behind it.
async fn running(
    directory: &Path,
    machine: &Machine,
    provider: &str,
    echoed: bool,
) -> HubController {
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    if provider == "claude-code" {
        controller.add_session("s").await;
    } else {
        let profile = login::sign_in_to_codex(&controller.store()).await;
        let named = |meta: &mut crate::core::SessionMeta| {
            meta.provider_account_id = profile.account_id.clone();
            meta.provider_auth_generation = Some(profile.generation);
        };
        controller.add_changed_session(provider, "s", named).await;
    }
    controller.submit("s", "a", "first").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    if echoed {
        machine.echo("s", "a", "first");
    }
    controller.submit("s", "b", "second").await;
    let wake = "__wake__s-1".into();
    (controller.hub()).submit_automatic("s", "wake".into(), wake, "schedule");
    machine.settled().await;
    controller
}

async fn part(controller: &mut HubController, machine: &Machine) {
    controller.disconnect();
    machine.part_worker("s");
    controller.reconnect(machine).await;
    machine.settled().await;
}

fn detail(controller: &HubController) -> Option<String> {
    let (log, _) = controller.hub().snapshot("s").unwrap();
    log.iter().rev().find_map(|entry| match &entry.event {
        crate::core::Event::Lifecycle { detail, .. } => Some(detail.clone()),
        _ => None,
    })?
}

fn queued(controller: &HubController) -> Vec<String> {
    let (queue, _) = controller.hub().queue_and_drafts("s", |_| true).unwrap();
    queue.into_iter().map(|row| row.text).collect()
}

/// The person presses Send now on the row with this text.
fn send_now(controller: &HubController, text: &str) {
    let (queue, _) = controller.hub().queue_and_drafts("s", |_| true).unwrap();
    let row = queue.iter().find(|row| row.text == text).unwrap();
    let person = &RequestCaller::Person;
    force_push_queued(controller.state(), person, "s", &row.id, Some("now"), None).unwrap();
}

/// Neither time nor opening the session sends anything.
async fn nothing_leaves(controller: &HubController, machine: &Machine, case: &str) {
    let _ = controller.state().supervisor.open("s");
    tokio::time::sleep(Duration::from_secs(5)).await;
    let sent = machine.settled().await;
    assert_eq!(sent.len(), 1, "{case}: {sent:?}");
    assert_eq!(queued(controller), ["second", "wake"], "{case}");
    assert_eq!(controller.hub().status("s"), Some(Status::Interrupted));
}

#[tokio::test]
async fn a_turn_without_a_worker_is_over_after_a_while_and_what_waits_stays() {
    for provider in PROVIDERS {
        for echoed in [false, true] {
            let case = format!("{provider} echoed {echoed}");
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let mut controller = running(directory.path(), &machine, provider, echoed).await;
            let mut workers = AbsentWorkers::after(LIMIT);
            // Its worker is there.
            for _ in 0..4 {
                assert_eq!(look(&mut workers, &controller, LONG), 0, "{case}");
                tokio::time::sleep(LIMIT / 3).await;
            }
            part(&mut controller, &machine).await;
            assert_eq!(look(&mut workers, &controller, LONG), 0, "{case}");
            tokio::time::sleep(LIMIT).await;
            // The Machine is there for too short a time.
            assert_eq!(look(&mut workers, &controller, LIMIT / 2), 0, "{case}");
            assert_eq!(controller.hub().status("s"), Some(Status::Busy), "{case}");
            assert_eq!(look(&mut workers, &controller, LONG), 1, "{case}");
            assert_eq!(detail(&controller).as_deref(), Some(ABSENT_WORKER_DETAIL));
            assert!(!controller.settle_handoffs(false).await);
            let first = (0, usize::from(!echoed), usize::from(echoed));
            assert_eq!(controller.seen("s", "first"), first, "{case}");
            nothing_leaves(&controller, &machine, &case).await;

            send_now(&controller, "second");
            assert!(machine.wait_for(2).await, "{case}");
            let sent = machine.settled().await;
            assert_eq!((sent.len(), sent[1].id.as_str()), (2, "b"), "{case}");
            assert_eq!(controller.seen("s", "first"), first, "{case}");
            controller.end(End::Release).await;
        }
    }
}

/// The time begins again whenever the worker was seen.
#[tokio::test]
async fn a_worker_that_comes_back_in_time_keeps_its_turn() {
    for provider in PROVIDERS {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = running(directory.path(), &machine, provider, true).await;
        let mut workers = AbsentWorkers::after(LIMIT);
        for _ in 0..2 {
            part(&mut controller, &machine).await;
            assert_eq!(look(&mut workers, &controller, LONG), 0);
            tokio::time::sleep(LIMIT * 2 / 3).await;
            assert_eq!(look(&mut workers, &controller, LONG), 0);
            machine.rejoin_worker("s");
            machine.settled().await;
            assert_eq!(look(&mut workers, &controller, LONG), 0);
        }
        tokio::time::sleep(LIMIT).await;
        assert_eq!(look(&mut workers, &controller, LONG), 0);
        assert_eq!(controller.hub().status("s"), Some(Status::Busy));
        assert_eq!(machine.settled().await.len(), 1);
        machine.finish("s");
        assert!(machine.wait_for(2).await, "{}", controller.explain().await);
        assert_eq!(machine.settled().await[1].id, "b");
        controller.end(End::Release).await;
    }
}

#[tokio::test]
async fn a_late_worker_has_its_turn_again_and_its_end_goes_on() {
    for provider in PROVIDERS {
        for ended in [false, true] {
            let case = format!("{provider} ended {ended}");
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let mut controller = running(directory.path(), &machine, provider, true).await;
            part(&mut controller, &machine).await;
            let mut workers = AbsentWorkers::after(Duration::ZERO);
            assert_eq!(look(&mut workers, &controller, LONG), 1, "{case}");
            nothing_leaves(&controller, &machine, &case).await;
            if ended {
                machine.finish_apart("s");
                machine.rejoin_worker("s");
                machine.send_held("s");
            } else {
                machine.rejoin_worker("s");
                until(&controller, "s", Status::Busy).await;
                assert_eq!(machine.settled().await.len(), 1, "{case}");
                machine.finish("s");
            }
            assert!(
                machine.wait_for(2).await,
                "{case}: {}",
                controller.explain().await
            );
            let sent = machine.settled().await;
            assert_eq!((sent.len(), sent[1].id.as_str()), (2, "b"), "{case}");
            assert_eq!(cancels(&machine), 0, "{case}");
            controller.end(End::Release).await;
        }
    }
}

/// The person does not wait for the end that cannot come.
#[tokio::test]
async fn a_stop_without_a_worker_ends_the_turn_at_once_and_sends_nothing() {
    for provider in PROVIDERS {
        for late in [false, true] {
            let case = format!("{provider} late {late}");
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let mut controller = running(directory.path(), &machine, provider, true).await;
            part(&mut controller, &machine).await;
            let supervisor = controller.state().supervisor.clone();
            for _ in 0..2 {
                supervisor.send("s", AgentCommand::Cancel).unwrap();
                assert_eq!(controller.hub().status("s"), Some(Status::Interrupted));
            }
            nothing_leaves(&controller, &machine, &case).await;
            // The next worker would get it.
            assert_eq!(cancels(&machine), 0, "{case}");
            if late {
                machine.rejoin_worker("s");
                until(&controller, "s", Status::Busy).await;
                machine.settled().await;
                assert_eq!(cancels(&machine), 1, "{case}");
                assert_eq!(machine.settled().await.len(), 1, "{case}");
            } else {
                send_now(&controller, "second");
                assert!(machine.wait_for(2).await, "{case}");
                assert_eq!(machine.settled().await[1].id, "b", "{case}");
                assert_eq!(cancels(&machine), 0, "{case}");
            }
            controller.end(End::Release).await;
        }
    }
}

/// With a worker, and while the Machine is away, a Stop is only asked for.
#[tokio::test]
async fn a_stop_waits_for_a_worker_that_may_be_there() {
    for away in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = running(directory.path(), &machine, "claude-code", true).await;
        if away {
            controller.disconnect();
        }
        let supervisor = controller.state().supervisor.clone();
        let _ = supervisor.send("s", AgentCommand::Cancel);
        assert_eq!(controller.hub().status("s"), Some(Status::Busy));
        if away {
            controller.reconnect(&machine).await;
        }
        assert_eq!(machine.settled().await.len(), 1);
        assert_eq!(controller.hub().status("s"), Some(Status::Busy));
        controller.end(End::Release).await;
    }
}
