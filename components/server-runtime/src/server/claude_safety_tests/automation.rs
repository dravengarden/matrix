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

/// Between two starts of an account, less what a busy host may lose.
const APART: Duration = Duration::from_secs(14);

/// The sessions that were asked to start since `from`, in order, and the time
/// between each two.
fn starts(machine: &Machine, from: usize) -> (Vec<String>, Vec<Duration>) {
    let asked = machine.asked_to_start().split_off(from);
    let apart = asked.windows(2).map(|two| two[1].1 - two[0].1).collect();
    (asked.into_iter().map(|(id, _)| id).collect(), apart)
}

/// Two runs of an account start a gap apart, whatever happened before. What a
/// person sends meanwhile does not wait for them.
#[tokio::test]
async fn runs_are_spaced_and_a_person_does_not_wait_for_them() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = account_in_use(directory.path(), &machine).await;
    let from = machine.asked_to_start().len();
    controller.start_run_in_turn("asess_a").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    let sent = tokio::time::Instant::now();
    controller.add_session("typed").await;
    controller.submit("typed", "now", "now").await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    assert!(sent.elapsed() < Duration::from_secs(5), "a person waited");
    controller.start_run_in_turn("asess_b").await;
    assert!(machine.wait_for(4).await, "{}", controller.explain().await);
    let (order, apart) = starts(&machine, from);
    assert_eq!(order, ["asess_a", "typed", "asess_b"]);
    assert!(apart[0] + apart[1] >= APART, "{apart:?}");
}

/// Runs that had their turn and were then held at the transport go out in turn
/// after the release, too: by then their sessions existed.
#[tokio::test]
async fn runs_held_at_the_transport_go_out_in_turn() {
    let [_, error, _] = refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = account_in_use(directory.path(), &machine).await;
    let login = controller.begin_sign_in().await;
    let from = machine.asked_to_start().len();
    for run in ["asess_a", "asess_b"] {
        controller.start_run(run).await.unwrap();
    }
    machine.settled().await;
    machine.fail(BEFORE, &error);
    machine.settled().await;
    controller.finish_sign_in(login).await;
    assert_eq!(sent(&machine).await, [BEFORE], "sent while held");
    controller.release_account().await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    let (order, apart) = starts(&machine, from);
    assert_eq!(order.len(), 2, "{order:?}");
    assert!(apart[0] >= APART, "{apart:?}");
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
