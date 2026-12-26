//! A connection ends while the Controller goes on, and nobody has answered for the last
//! prompt or message. No later connection writes it again, whatever holds the account.
use std::time::Duration;

use super::Controller as _;
use super::cases::refusals;
use super::hub::HubController;
use super::machine::Machine;

const S: &str = "claude";
const OTHER: &str = "claude-other";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lost {
    /// On the way to its worker.
    Prompt,
    /// The worker has it, and nothing it says ever arrives.
    Answer,
    /// The worker has it, and says so on the next connection.
    First,
}

fn written(machine: &Machine, kind: &str) -> usize {
    let commands = machine.commands();
    commands.iter().filter(|c| c.starts_with(kind)).count()
}

async fn until(what: &str, controller: &HubController, done: impl Fn() -> bool) {
    for _ in 0..3_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}\n{}", controller.explain().await);
}

async fn cut_after_a_send(lost: Lost, held: bool) {
    let case = format!("{lost:?}, held: {held}");
    let [_, refusal, _] = &refusals();
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    for session in [S, OTHER] {
        controller.add_session(session).await;
        controller.submit(session, "before", "before").await;
    }
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.finish(S);
    machine.settled().await;

    match lost {
        Lost::Prompt => machine.lose_prompts(true),
        Lost::Answer => machine.set_silent(true),
        Lost::First => machine.hold_events(true),
    }
    controller.submit(S, "once", "once").await;
    until("the prompt is written", &controller, || {
        written(&machine, "prompt") == 3
    })
    .await;
    if held {
        machine.fail(OTHER, refusal);
        machine.settled().await;
    }
    machine.lose_prompts(false);
    machine.set_silent(false);
    machine.hold_events(false);
    let place = if lost == Lost::First {
        (0, 0, 1)
    } else {
        (0, 1, 0)
    };
    for _ in 0..2 {
        controller.reconnect(&machine).await;
        // Longer than the heartbeat, and than the time between two sessions.
        tokio::time::sleep(Duration::from_secs(20)).await;
        machine.settled().await;
        assert_eq!(written(&machine, "prompt"), 3, "{case}");
        assert_eq!(controller.seen(S, "once"), place, "{case}");
    }
    if held {
        controller.release_account().await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        machine.settled().await;
        assert_eq!(written(&machine, "prompt"), 3, "{case}, released");
        assert_eq!(controller.seen(S, "once"), place, "{case}, released");
    }
}

#[tokio::test]
async fn a_lost_prompt_is_written_once() {
    tokio::join!(
        cut_after_a_send(Lost::Prompt, false),
        cut_after_a_send(Lost::Prompt, true)
    );
}

#[tokio::test]
async fn a_prompt_whose_answer_is_lost_is_written_once() {
    tokio::join!(
        cut_after_a_send(Lost::Answer, false),
        cut_after_a_send(Lost::Answer, true)
    );
}

#[tokio::test]
async fn a_prompt_that_the_worker_shows_later_is_written_once() {
    tokio::join!(
        cut_after_a_send(Lost::First, false),
        cut_after_a_send(Lost::First, true)
    );
}

/// The Machine never answers for a message to the running turn.
#[tokio::test]
async fn a_message_to_a_turn_is_written_once() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.add_session(S).await;
    controller.submit(S, "first", "first").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.settled().await;
    controller.submit(S, "more", "more").await;
    machine.settled().await;
    controller.steer(S, "more").await;
    until("the message is written", &controller, || {
        machine.steered() == 1
    })
    .await;
    for _ in 0..2 {
        controller.reconnect(&machine).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        machine.settled().await;
        assert_eq!((machine.steered(), written(&machine, "prompt")), (1, 1));
        let (queue, drafts, _) = controller.seen(S, "more");
        assert_eq!(queue + drafts, 1, "its text is kept once");
    }
    // The turn may have had it, so it does not leave as a prompt of its own either.
    machine.finish(S);
    tokio::time::sleep(Duration::from_secs(20)).await;
    machine.settled().await;
    assert_eq!((machine.steered(), written(&machine, "prompt")), (1, 1));
    let (queue, drafts, _) = controller.seen(S, "more");
    assert_eq!(queue + drafts, 1, "its text is kept once");
}
