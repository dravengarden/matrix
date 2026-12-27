//! A session starts a second time on the same connection. The Machine does not
//! answer a start that succeeds, it only reports the worker. What holds a start
//! back holds the second one back too, also when no prompt comes with it.
use std::time::{Duration, Instant};

use super::Controller;
use super::crash_loop::{LONG, create, looping, send, signed_in};
use super::hub::{HubController, hold_account};
use super::login::MACHINE;
use super::machine::Machine;
use crate::core::Status;
use crate::prompt_origin::RequestCaller;
use crate::server::client_commands::open_session_command;

const GAP: Duration = Duration::from_secs(12);
/// What a busy host may lose of it.
const SLACK: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_secs(6);

/// `session` runs its first prompt and is put to sleep.
async fn start_and_sleep(controller: &HubController, machine: &Machine, session: &str) {
    let before = machine.delivered().len();
    controller.submit(session, session, session).await;
    let arrived = machine.wait_for(before + 1).await;
    assert!(arrived, "{}", controller.explain().await);
    machine.finish(session);
    sleeps(controller, machine, session).await;
}

async fn sleeps(controller: &HubController, machine: &Machine, session: &str) {
    machine.settled().await;
    let supervisor = &controller.state().supervisor;
    supervisor.hibernate_session(session).unwrap();
    let asleep = async {
        while supervisor.has_live_worker(session)
            || controller.hub().status(session) != Some(Status::Exited)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let asleep = tokio::time::timeout(Duration::from_secs(60), asleep).await;
    assert!(asleep.is_ok(), "{}", controller.explain().await);
}

fn open(controller: &HubController, session: &str) {
    let person = RequestCaller::Person;
    open_session_command(controller.state(), session.into(), &person).unwrap();
}

/// A person opens `session`, which the Controller still shows as running. That
/// asks for a worker without a prompt, and nothing earlier asks the account.
fn open_shown_running(controller: &HubController, session: &str) {
    controller.hub().set_status(session, Status::Running, None);
    open(controller, session);
}

/// When the Machine had `count` launches.
async fn launches(controller: &HubController, machine: &Machine, count: usize) -> Instant {
    let launched = async {
        while machine.launches() < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let launched = tokio::time::timeout(Duration::from_secs(60), launched).await;
    assert!(launched.is_ok(), "{}", controller.explain().await);
    assert_eq!(machine.launches(), count);
    Instant::now()
}

async fn starts_nothing(controller: &HubController, machine: &Machine) {
    let before = machine.launches();
    tokio::time::sleep(QUIET).await;
    assert_eq!(machine.launches(), before, "{}", controller.explain().await);
}

#[tokio::test]
async fn a_second_start_waits_while_the_controller_crashes_in_a_loop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = looping(directory.path(), &machine, LONG).await;
    let person = signed_in(RequestCaller::Person, true);
    create(&controller, &person, "mine").await;
    send(&controller, &person, "mine", "go").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.finish("mine");
    sleeps(&controller, &machine, "mine").await;
    controller.start_without_gap();

    open_shown_running(&controller, "mine");
    starts_nothing(&controller, &machine).await;
}

#[tokio::test]
async fn a_second_start_waits_for_the_hold() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.add_session("one").await;
    start_and_sleep(&controller, &machine, "one").await;
    let launch = machine.launched("one").unwrap();
    hold_account(controller.state(), "one").await;

    // Opening it asks the account once. The hold came right after that.
    let runtime = controller.state().runtime_router.runtime(MACHINE).unwrap();
    runtime.ensure(launch);
    starts_nothing(&controller, &machine).await;
    controller.release_account().await;
    launches(&controller, &machine, 2).await;
}

#[tokio::test]
async fn a_second_start_keeps_the_time_between_two_starts() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    for session in ["one", "two", "three"] {
        controller.add_session(session).await;
    }
    start_and_sleep(&controller, &machine, "one").await;
    controller.pace_starts(GAP);
    controller.submit("two", "two", "two").await;
    let two = launches(&controller, &machine, 2).await;

    open_shown_running(&controller, "one");
    let again = launches(&controller, &machine, 3).await;
    // It counts as a start for the one after it.
    controller.submit("three", "three", "three").await;
    let three = launches(&controller, &machine, 4).await;

    let apart = [again - two, three - again];
    assert!(apart.iter().all(|time| *time >= GAP - SLACK), "{apart:?}");
}

/// One that is shown as asleep, only to read it. Its next prompt starts it.
#[tokio::test]
async fn a_person_who_opens_a_sleeping_session_starts_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.add_session("one").await;
    start_and_sleep(&controller, &machine, "one").await;

    open(&controller, "one");
    starts_nothing(&controller, &machine).await;
}
