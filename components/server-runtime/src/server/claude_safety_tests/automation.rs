//! What the prompt of an automation's run does when the account says "wait".
//! It goes to the supervisor directly, without a queue behind it.

use std::time::Duration;

use super::cases::refusals;
use super::hub::HubController;
use super::machine::Machine;
use super::{Controller as _, End};

const BEFORE: &str = "claude-before";
const RUN: &str = "asess_run";
/// Longer than the heartbeat that retries what waits for the transport.
const HEARTBEAT_OVER: Duration = Duration::from_secs(12);

/// One session of the account has a running turn.
async fn account_in_use(directory: &std::path::Path, machine: &Machine) -> HubController {
    let controller = HubController::start(directory, machine).await;
    controller.add_session(BEFORE).await;
    controller.submit(BEFORE, "first", "first").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    controller
}

async fn sent(machine: &Machine) -> Vec<String> {
    tokio::time::sleep(HEARTBEAT_OVER).await;
    let delivered = machine.settled().await;
    delivered.into_iter().map(|prompt| prompt.session).collect()
}

/// Held before the run starts: refused at once. Nothing waits, so the release
/// sends nothing either. A queued prompt would go out then.
#[tokio::test]
async fn a_held_account_refuses_the_run_and_keeps_nothing() {
    let [_, error, _] = refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = account_in_use(directory.path(), &machine).await;
    machine.fail(BEFORE, &error);
    assert_eq!(machine.settled().await.len(), 1);
    assert!(controller.start_run(RUN).await.is_err());
    controller.release_account().await;
    assert_eq!(sent(&machine).await, [BEFORE]);
    assert!(machine.launched(RUN).is_none());
}

/// Held after the launch check: launch and prompt wait at the transport and go
/// out once, in the same session, after the release. If the run was stopped
/// meanwhile, neither goes out.
#[tokio::test]
async fn a_run_held_at_the_transport_goes_out_once_unless_it_was_stopped() {
    let [_, error, _] = refusals();
    for stopped in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = account_in_use(directory.path(), &machine).await;
        let login = controller.begin_sign_in().await;
        controller.start_run(RUN).await.unwrap();
        machine.settled().await;
        machine.fail(BEFORE, &error);
        machine.settled().await;
        controller.finish_sign_in(login).await;
        assert_eq!(sent(&machine).await, [BEFORE], "sent while held");
        if stopped {
            let supervisor = &controller.state().supervisor;
            supervisor.cancel_automation_turn(RUN).unwrap();
            assert_eq!(supervisor.stop_automation_worker(RUN), Ok(false));
        }
        controller.release_account().await;
        let expected = [BEFORE, RUN];
        let expected = &expected[..if stopped { 1 } else { 2 }];
        assert_eq!(sent(&machine).await, expected, "stopped: {stopped}");
        assert_eq!(machine.launched(RUN).is_none(), stopped);
    }
}

/// The spacing after a release concerns sessions that existed before it. The
/// session of a run is always new, so two runs start together, as two new
/// sessions of a person do.
#[tokio::test]
async fn runs_after_a_release_are_not_spaced() {
    let [_, error, _] = refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = account_in_use(directory.path(), &machine).await;
    machine.fail(BEFORE, &error);
    machine.settled().await;
    controller.release_account().await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    let from = machine.asked_to_start().len();
    let runs = ["asess_a", "asess_b"];
    for run in runs {
        controller.start_run(run).await.unwrap();
    }
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    let asked = machine.asked_to_start().split_off(from);
    assert_eq!(asked.len(), 2);
    let apart = asked[1].1.duration_since(asked[0].1);
    assert!(apart < Duration::from_secs(5), "{apart:?}");
}

/// A stop that comes after the run is bound and before its prompt is handed
/// over: the prompt is refused, now and after a restart.
#[tokio::test]
async fn a_run_stopped_before_its_prompt_is_handed_over_sends_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = account_in_use(directory.path(), &machine).await;
    let prompt = controller.prepare_run(RUN).await;
    let supervisor = &controller.state().supervisor;
    assert_eq!(supervisor.stop_automation_worker(RUN), Ok(false));
    assert!(supervisor.send(RUN, prompt).is_err());
    assert_eq!(sent(&machine).await, [BEFORE]);
    controller.end(End::Release).await;
    let _controller = HubController::start(directory.path(), &machine).await;
    assert_eq!(sent(&machine).await, [BEFORE], "after a restart");
    assert!(machine.launched(RUN).is_none());
}

/// What waits at the transport is only in memory: the next process does not
/// send it, and the scheduler settles the run. Neither the stored session nor
/// the record of the handover brings it back, whether it was stopped or not.
#[tokio::test]
async fn a_waiting_run_is_not_sent_after_a_restart() {
    let [_, error, _] = refusals();
    let ends = [End::Crash, End::Release];
    for (how, stopped) in ends.into_iter().flat_map(|how| [(how, false), (how, true)]) {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = account_in_use(directory.path(), &machine).await;
        let login = controller.begin_sign_in().await;
        controller.start_run(RUN).await.unwrap();
        assert_eq!(machine.settled().await.len(), 1, "not waiting");
        machine.fail(BEFORE, &error);
        machine.settled().await;
        if stopped {
            let supervisor = &controller.state().supervisor;
            assert_eq!(supervisor.stop_automation_worker(RUN), Ok(false));
        }
        controller.end(how).await;
        let controller = HubController::start(directory.path(), &machine).await;
        controller.finish_sign_in(login).await;
        controller.release_account().await;
        assert_eq!(
            sent(&machine).await,
            [BEFORE],
            "{how:?}, stopped: {stopped}"
        );
        assert!(machine.launched(RUN).is_none());
    }
}
