//! The wakeups that agents ask for, in the Hub.
use super::hub::HubController;
use super::machine::Machine;
use super::moved_session::PROVIDER;
use super::{Controller, End};

/// The Claude CLI wakes itself, so Matrix sends nothing for it, also not when
/// the worker repeats the request to the next Controller.
#[tokio::test]
async fn only_an_agent_that_does_not_wake_itself_gets_a_wakeup() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.add_session("claude").await;
    controller.add_session_of(PROVIDER, "other").await;
    controller.submit("claude", "a", "work").await;
    controller.submit("other", "b", "work").await;
    assert!(machine.wait_for(2).await);
    machine.settled().await;
    machine.lose_acks(true);
    machine.ask_wakeup("claude", "go on");
    machine.ask_wakeup("other", "go on");
    machine.settled().await;
    let armed = async |controller: &HubController| {
        let rows = controller.store().load_wakeups().await.unwrap();
        let sessions: Vec<_> = rows.into_iter().map(|(session, _, _)| session).collect();
        (sessions, controller.hub().has_wakeup("claude"))
    };
    assert_eq!(armed(&controller).await, (vec!["other".to_owned()], false));

    machine.finish_all();
    machine.settled().await;
    controller.end(End::Crash).await;
    machine.lose_acks(false);
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    let sent = machine.settled().await;
    assert_eq!(armed(&controller).await, (vec!["other".to_owned()], false));
    assert_eq!(sent.len(), 2, "{}", controller.explain().await);
}
