//! The sidebar's orders name Claude sessions, but moving them to the Home
//! ledger, starting with them there and reordering concern no session.

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller as _, End};
use crate::server::library;
use crate::server::principal::tests::{open, state};

fn commands(machine: &Machine) -> Vec<String> {
    let mut commands = machine.commands();
    commands.sort();
    commands
}

/// The same starts and stops, with and without the library in the Home.
async fn run(moved: bool) -> Vec<Vec<String>> {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let mut controller = HubController::start(dir, &machine).await;
    let sessions = ["claude-1", "claude-2", "claude-3"];
    for session in sessions {
        controller.add_session(session).await;
    }
    controller.submit("claude-1", "only", "only").await;
    assert!(machine.wait_for(1).await);
    machine.finish_all();
    machine.settled().await;
    let mut seen = vec![commands(&machine)];
    let home = open(dir).await;
    for (n, how) in [End::Crash, End::Release].into_iter().enumerate() {
        let store = controller.store();
        if moved && n == 0 {
            store.locate_library(Some(state(dir)), None).await.unwrap();
            library::tests::move_to(&store, &home, dir).await.unwrap();
        }
        assert_eq!(store.library_is_home().await, moved);
        let mut order = sessions;
        order.rotate_left(n + 1);
        let keys = order.map(|id| format!("session:{id}"));
        let hub = controller.hub();
        for (list, order) in [
            ("order", order.map(String::from)),
            ("workspace-order", keys),
        ] {
            let args = serde_json::json!({ "order": order });
            hub.sync_apply(list, format!("move-{n}"), "reorder", &args)
                .unwrap();
        }
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        assert!(store.settle_library().await);
        assert_eq!(machine.settled().await.len(), 1);
        seen.push(commands(&machine));
        controller.end(how).await;
        controller = HubController::start_with(dir, &machine, moved.then(|| state(dir))).await;
        assert_eq!(controller.store().library_is_home().await, moved);
        let restored = controller.hub().session_list();
        let restored: Vec<_> = restored.iter().map(|meta| meta.id.as_str()).collect();
        assert_eq!(restored, order);
        assert_eq!(machine.settled().await.len(), 1);
        seen.push(commands(&machine));
        if moved {
            library::start(Some(&controller.store()), &home.service, &controller.hub()).await;
        }
    }
    seen
}

#[tokio::test]
async fn moving_and_reordering_the_sidebar_sends_a_machine_nothing() {
    let (today, moved) = tokio::join!(run(false), run(true));
    // Neither the move nor a reorder sends a command.
    for seen in [&today, &moved] {
        assert_eq!(seen[0], seen[1]);
        assert_eq!(seen[2], seen[3]);
    }
    // And a start sends the same commands wherever the orders are.
    assert_eq!(today, moved);
}
