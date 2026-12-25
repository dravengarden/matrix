//! A prompt that the store could not record goes back to the queue, and the session asks
//! a person to send it again. Whatever the worker or a restart reports, nothing else
//! sends it, or the person who follows that text gets the work twice.
use std::path::Path;
use std::time::Duration;

use super::hub::{Gate, HubController};
use super::machine::Machine;
use super::not_stored::refuse_records;
use super::{Controller, End};
use crate::core::Status;
use crate::prompt_origin::RequestCaller;

/// More than one round of maintenance.
const ROUNDS: Duration = Duration::from_secs(5);

/// `typed` is in the queue again, with `behind` after it.
async fn until_back(controller: &HubController, gate: &Gate) {
    for _ in 0..3_000 {
        let queued = |text| controller.seen("s", text).0 == 1;
        if gate.left("typed") == 1 && queued("typed") && queued("behind") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{}", controller.explain().await);
}

/// The store refused the record of `typed` and works again. `live`: the session has an
/// idle worker.
async fn begin(directory: &Path, machine: &Machine, gate: &Gate, live: bool) -> HubController {
    let controller = HubController::start_held(directory, machine, None, gate).await;
    controller.add_session("s").await;
    if live {
        controller.submit("s", "first", "first").await;
        assert!(machine.wait_for(1).await, "{}", controller.explain().await);
        machine.finish("s");
        machine.settled().await;
    }
    refuse_records(&controller.store(), true).await;
    // Both are there before the first one comes back.
    gate.open(false);
    controller.submit("s", "typed", "typed").await;
    controller.submit("s", "behind", "behind").await;
    gate.open(true);
    until_back(&controller, gate).await;
    refuse_records(&controller.store(), false).await;
    controller
}

fn sent(machine: &Machine) -> Vec<String> {
    let delivered = machine.delivered().into_iter().map(|sent| sent.id);
    delivered.filter(|id| id != "first").collect()
}

/// Nobody has sent it. A person does, once, and the one behind it follows.
async fn only_a_person_sends_it(controller: &HubController, machine: &Machine, gate: &Gate) {
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(sent(machine), [""; 0], "{}", controller.explain().await);
    assert_eq!(gate.left("behind"), 0);
    controller.hub().drain_now("s", &RequestCaller::Person);
    for ids in [&["typed"][..], &["typed", "behind"]] {
        for _ in 0..3_000 {
            if sent(machine).len() >= ids.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(sent(machine), ids, "{}", controller.explain().await);
        machine.finish("s");
    }
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(sent(machine), ["typed", "behind"]);
    let info = controller.hub().session_info("s").unwrap();
    assert_eq!(info.meta.resource_wait, None);
}

async fn a_report(live: bool, status: Status, detail: Option<&str>) {
    let directory = tempfile::tempdir().unwrap();
    let (machine, gate) = (Machine::default(), Gate::default());
    let controller = begin(directory.path(), &machine, &gate, live).await;
    for _ in 0..3 {
        let detail = detail.map(str::to_owned);
        controller.hub().set_status("s", status, detail);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert_eq!(gate.left("typed"), 1, "{}", controller.explain().await);
    only_a_person_sends_it(&controller, &machine, &gate).await;
}

/// A live worker reports it with every step.
#[tokio::test]
async fn running_again_and_again_does_not_send_it() {
    a_report(true, Status::Running, None).await;
}

/// New work wakes such a session.
#[tokio::test]
async fn a_sleeping_worker_is_not_woken_for_it() {
    a_report(false, Status::Exited, Some("hibernated")).await;
}

#[tokio::test]
async fn a_restart_with_a_live_worker_does_not_send_it() {
    let directory = tempfile::tempdir().unwrap();
    let (machine, gate) = (Machine::default(), Gate::default());
    let controller = begin(directory.path(), &machine, &gate, true).await;
    controller.end(End::Crash).await;
    let gate = Gate::default();
    let controller = HubController::start_held(directory.path(), &machine, None, &gate).await;
    tokio::time::sleep(ROUNDS).await;
    // The worker is there, and says so once more.
    controller.hub().set_status("s", Status::Running, None);
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(gate.left("typed"), 0, "{}", controller.explain().await);
    only_a_person_sends_it(&controller, &machine, &gate).await;
}
