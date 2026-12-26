//! The connection to the broker ends before the answer to a prompt, and the same runtime
//! connects again and writes the prompt again. The broker began anew meanwhile, so its
//! refusal says nothing about the first write.
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::hub::HubController;
use super::machine::Machine;
use super::moved_session::PROVIDER as OTHER;
use super::{Controller as _, End};
use crate::prompt_origin::RequestCaller;

const S: &str = "s";
const CLAUDE: &str = "claude-code";
const TEXT: &str = "the whole text";
const UNHANDED: &str = "unhanded: machine floor refused";

/// Why the broker refuses the second write.
#[derive(Clone, Copy, Debug)]
enum Refuses {
    /// The worker of the same epoch has crashed.
    Crashed,
    For(&'static str),
}

fn written(machine: &Machine) -> usize {
    let commands = machine.commands();
    commands.iter().filter(|c| c.starts_with("prompt")).count()
}

/// How often an agent got the prompt.
fn got(machine: &Machine) -> usize {
    let delivered = machine.delivered();
    delivered.iter().filter(|sent| sent.id == "a").count()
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

/// An idle session, on a broker that takes further connections.
async fn idle(provider: &str, directory: &Path, machine: &Machine) -> HubController {
    machine.listen(directory.join("broker.sock"));
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    if provider == CLAUDE {
        controller.add_session(S).await;
    } else {
        controller.add_session_of(provider, S).await;
    }
    controller.submit(S, "first", "first").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.finish(S);
    machine.settled().await;
    controller
}

fn attachment() -> serde_json::Value {
    json!({"type": "resource_link", "uri": "file:///notes.txt", "name": "notes.txt"})
}

/// The worker takes the prompt, and its answer is lost with the connection.
async fn taken_unanswered(controller: &HubController, machine: &Machine) {
    machine.set_silent(true);
    let content = vec![attachment()];
    let id = Some("a".to_owned());
    (controller.hub()).submit(S, TEXT.into(), content, id, &RequestCaller::Person);
    until("the prompt arrives", controller, || got(machine) == 1).await;
    machine.set_silent(false);
}

/// The broker starts anew, and the prompt is written to it again and refused.
async fn written_again(controller: &HubController, machine: &Machine, refuses: Refuses) {
    match refuses {
        Refuses::Crashed => machine.crash_unheard(S),
        Refuses::For(reason) => machine.refuse_prompts(Some(reason)),
    }
    let before = machine.connections();
    machine.drop_connection();
    until("it connects again", controller, || {
        machine.connections() > before
    })
    .await;
    until("the prompt is written again", controller, || {
        written(machine) == 3
    })
    .await;
    machine.refuse_prompts(None);
}

/// Nothing sends it again, and a person finds all of it once.
async fn waits_for_a_person(controller: &HubController, machine: &Machine, case: &str) {
    let hub = controller.hub();
    for _ in 0..2 {
        hub.retry_connected_wait(S);
        hub.retry_resource_wait(S);
        tokio::time::sleep(Duration::from_secs(10)).await;
        machine.settled().await;
        assert_eq!(written(machine), 3, "{case}");
        hub.activate_all_drafts(S, &RequestCaller::Person);
    }
    let (queue, drafts) = hub.queue_and_drafts(S, |_| true).unwrap();
    assert_eq!((queue.len(), drafts.len()), (0, 1), "{case}");
    assert_eq!(drafts[0].text, TEXT, "{case}");
    assert!(drafts[0].content.contains(&attachment()), "{drafts:?}");
}

async fn refused_after_a_repeat(provider: &str, refuses: Refuses) {
    let case = format!("{provider}, {refuses:?}");
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = idle(provider, directory.path(), &machine).await;
    let mut shown = controller.hub().subscribe();
    taken_unanswered(&controller, &machine).await;
    written_again(&controller, &machine, refuses).await;
    waits_for_a_person(&controller, &machine, &case).await;
    let mut told = false;
    while let Ok(said) = shown.try_recv() {
        told |= matches!(&*said, crate::core::Outbound::Error { message, .. }
            if message.contains("may already have"));
    }
    assert!(
        told || matches!(refuses, Refuses::For(why) if why != UNHANDED),
        "{case}"
    );
    // The agent shows it after all.
    machine.echo(S, "a", TEXT);
    machine.settled().await;
    assert_eq!(written(&machine), 3, "{case}");
    let (queue, drafts, transcript) = controller.seen(S, TEXT);
    assert_eq!((queue, transcript), (0, 1), "{case}: {drafts}");
}

#[tokio::test]
async fn a_prompt_that_is_refused_after_a_repeat_waits_for_a_person() {
    tokio::join!(
        refused_after_a_repeat(CLAUDE, Refuses::Crashed),
        refused_after_a_repeat(OTHER, Refuses::Crashed),
        refused_after_a_repeat(CLAUDE, Refuses::For(UNHANDED)),
        refused_after_a_repeat(OTHER, Refuses::For(UNHANDED)),
    );
}

/// The broker is the same one, and knows of the first write.
#[tokio::test]
async fn a_broker_that_remembers_the_first_write_changes_nothing() {
    let known = Refuses::For("delivery_ambiguous: original prompt handoff unconfirmed");
    tokio::join!(
        refused_after_a_repeat(CLAUDE, known),
        refused_after_a_repeat(OTHER, known),
    );
}

/// The first and only write: no agent has it, and it leaves once more.
#[tokio::test]
async fn a_prompt_that_is_refused_at_once_goes_back_and_leaves_once() {
    for provider in [CLAUDE, OTHER] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = idle(provider, directory.path(), &machine).await;
        machine.refuse_prompts(Some(UNHANDED));
        controller.submit(S, "a", TEXT).await;
        until("it is refused", &controller, || machine.refusals() > 0).await;
        machine.refuse_prompts(None);
        until("it arrives", &controller, || got(&machine) == 1).await;
        machine.finish_all();
        machine.settled().await;
        assert_eq!(got(&machine), 1, "{provider}");
        assert_eq!(controller.drafts(S), 0, "{provider}");
    }
}

/// The next Controller does not write it again. A refusal that comes only now does not
/// say what became of it either.
#[tokio::test]
async fn a_refusal_for_an_earlier_controller_leaves_the_text_to_a_person() {
    for provider in [CLAUDE, OTHER] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = idle(provider, directory.path(), &machine).await;
        machine.lose_prompts(true);
        controller.submit(S, "a", TEXT).await;
        until("it is written", &controller, || {
            machine.lost_prompt().is_some()
        })
        .await;
        controller.end(End::Crash).await;
        machine.lose_prompts(false);
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        let command = machine.lost_prompt().unwrap();
        machine.refuse_late_for(S, &command, UNHANDED);
        machine.settled().await;
        controller.settle_handoffs(false).await;
        machine.settled().await;
        assert_eq!(controller.seen(S, TEXT), (0, 1, 0), "{provider}");
        assert_eq!(written(&machine), 2, "{provider}");
    }
}
