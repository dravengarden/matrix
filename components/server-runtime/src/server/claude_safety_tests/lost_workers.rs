//! A prompt that a worker accepted and never showed, and what becomes of its text.
use std::time::Duration;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};

/// How the Controller hears that the worker is gone.
#[derive(Clone, Copy, Debug)]
enum Gone {
    /// The Machine tells it at once.
    Told,
    /// The worker tells it itself.
    Tells,
    /// The Machine comes back without it.
    Missing,
}

async fn begun(directory: &std::path::Path, machine: &Machine) -> HubController {
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    controller.add_session("claude").await;
    controller
}

async fn drafts(controller: &HubController, count: usize) {
    for _ in 0..500 {
        if controller.drafts("claude") == count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never {count} drafts\n{}", controller.explain().await);
}

#[tokio::test]
async fn a_prompt_whose_worker_is_gone_is_a_draft_or_in_the_transcript() {
    for echoed in [false, true] {
        for gone in [Gone::Told, Gone::Tells, Gone::Missing] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let mut controller = begun(directory.path(), &machine).await;
            controller.submit("claude", "a", "do it").await;
            assert!(machine.wait_for(1).await);
            if echoed {
                machine.echo("claude", "a", "do it");
            }
            machine.settled().await;
            // Nothing is decided while its worker is there.
            assert!(!controller.settle_handoffs(false).await);
            assert_eq!(controller.drafts("claude"), 0);
            match gone {
                Gone::Told => machine.lose_worker("claude"),
                Gone::Tells => machine.crash_worker("claude"),
                Gone::Missing => {
                    controller.disconnect();
                    machine.lose_workers();
                    controller.reconnect(&machine).await;
                }
            }
            machine.settled().await;
            assert!(!controller.settle_handoffs(false).await);
            let case = format!("echoed {echoed}, {gone:?}");
            let expected = (0, usize::from(!echoed), usize::from(echoed));
            assert_eq!(controller.seen("claude", "do it"), expected, "{case}");
            // Neither a new worker nor the next process sends it or loses it.
            let more = usize::from(!matches!(gone, Gone::Missing));
            if more == 1 {
                controller.submit("claude", "b", "next").await;
                assert!(machine.wait_for(2).await, "{case}");
                assert!(!controller.settle_handoffs(false).await);
            }
            controller.end(End::Crash).await;
            let controller = HubController::start(directory.path(), &machine).await;
            controller.settle_handoffs(false).await;
            assert_eq!(controller.seen("claude", "do it"), expected, "{case}");
            let sent = machine.settled().await;
            assert_eq!(sent.iter().filter(|one| one.id == "a").count(), 1, "{case}");
            assert_eq!(sent.len(), 1 + more, "{case}: {sent:?}");
        }
    }
}

/// The next prompt goes to a new worker before anybody has looked.
#[tokio::test]
async fn a_new_worker_does_not_hide_the_prompt_of_the_one_before() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = begun(directory.path(), &machine).await;
    controller.submit("claude", "a", "do it").await;
    assert!(machine.wait_for(1).await);
    machine.settled().await;
    machine.lose_worker("claude");
    machine.settled().await;
    controller.submit("claude", "b", "next").await;
    assert!(machine.wait_for(2).await);
    machine.settled().await;
    assert!(!controller.settle_handoffs(false).await);
    assert_eq!(controller.seen("claude", "do it"), (0, 1, 0));
    assert_eq!(controller.seen("claude", "next").1, 0);
    assert_eq!(machine.settled().await.len(), 2);
}

/// The Machine has the prompt, and the connection is lost before anybody hears so.
#[tokio::test]
async fn a_late_echo_takes_back_the_draft_that_nobody_changed() {
    for edited in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = begun(directory.path(), &machine).await;
        machine.hold_events(true);
        controller.submit("claude", "a", "do it").await;
        assert!(machine.wait_for(1).await);
        controller.disconnect();
        drafts(&controller, 1).await;
        if edited {
            controller.edit_drafts("claude", "do it better");
        }
        machine.hold_events(false);
        controller.reconnect(&machine).await;
        machine.settled().await;
        drafts(&controller, usize::from(edited)).await;
        assert_eq!(controller.seen("claude", "do it"), (0, 0, 1), "{edited}");
        assert_eq!(machine.settled().await.len(), 1, "{edited}: sent again");
        controller.end(End::Crash).await;
        let controller = HubController::start(directory.path(), &machine).await;
        controller.settle_handoffs(false).await;
        assert_eq!(controller.drafts("claude"), usize::from(edited));
    }
}
