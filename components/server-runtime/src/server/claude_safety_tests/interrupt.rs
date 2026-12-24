//! A message that ends the running turn, while its account becomes held.
use std::time::Duration;

use super::Controller as _;
use super::hub::{HubController, hold_account};
use super::machine::Machine;
use crate::prompt_origin::RequestCaller;
use crate::server::send_delivery;

const SESSION: &str = "claude-0";

/// The queue of the session is held first, in the store. When the account is
/// refused during that write, the turn is left alone: the message could not follow.
#[tokio::test]
async fn an_account_held_while_an_interrupt_is_prepared_keeps_its_turn() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.add_session(SESSION).await;
    controller.submit(SESSION, "first", "first").await;
    let state = controller.state();
    let running = async {
        loop {
            match state.supervisor.delivery_target(SESSION) {
                Some(target) if machine.running() == 1 => return target,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let running = tokio::time::timeout(Duration::from_secs(60), running);
    let target = running.await.expect("a turn runs");
    let request = serde_json::from_value(serde_json::json!({
        "text": "instead", "delivery": "interrupt", "operation": "op", "target": target,
    }))
    .unwrap();

    let write = send_delivery::stall_holds().await;
    let caller = RequestCaller::Person;
    let mut interrupt = Box::pin(send_delivery::interrupt_once(
        state, SESSION, &caller, &request,
    ));
    // Polled once: it has passed the checks and waits for the write.
    tokio::select! {
        biased;
        receipt = &mut interrupt => panic!("not waiting: {receipt}"),
        () = std::future::ready(()) => {}
    }
    hold_account(state, SESSION).await;
    drop(write);

    let receipt = tokio::time::timeout(Duration::from_secs(60), interrupt);
    let receipt = receipt.await.expect("the turn was cancelled");
    assert_eq!(receipt["status"], "not_delivered", "{receipt}");
    assert_eq!(state.hub.delivery_hold(SESSION), None, "the queue is held");
    machine.settled().await;
    assert_eq!((machine.cancelled(), machine.running()), (0, 1));
}
