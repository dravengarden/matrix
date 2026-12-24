//! Wrap-up in both kinds of sessions. No worker runs here, so no agent is asked:
//! what waits, what leaves and what the client hears is the same.
use super::*;

/// Any Provider: only the hint depends on it.
const PROVIDER: &str = "codex";

fn waiting(desk: &Desk, session: &str) -> Vec<Value> {
    let value = desk.value(session);
    let queue = value["queue"].as_array().unwrap().iter();
    queue.map(|row| row["text"].clone()).collect()
}

fn heard(desk: &mut Desk) -> Vec<(String, CommandOutcome)> {
    let results = desk.results().into_iter();
    results.map(|(cmid, outcome, _)| (cmid, outcome)).collect()
}

fn message(cmid: &str) -> Value {
    let mut message = submit(cmid);
    message["wrap_up"] = json!(true);
    message
}

#[tokio::test]
async fn a_wrap_up_does_the_same_for_both_kinds_of_sessions() {
    let mut desk = Desk::new(PROVIDER).await;
    let mut seen = Vec::new();
    for session in [HUB, ACTOR] {
        let mut steps = Vec::new();
        for command in [
            submit("a"),
            submit("b"),
            message("c"),
            message("c"),
            json!({"type": "add_draft", "text": "text of d", "cmid": "d"}),
            // Nobody may ask for a message that is not named, or with a force.
            json!({"type": "submit", "text": "x", "wrap_up": true}),
            json!({"type": "submit", "text": "x", "cmid": "f", "force": true, "wrap_up": true}),
            json!({"type": "submit", "text": " ", "cmid": "e", "wrap_up": true}),
        ] {
            let accepted = desk.ask(session, &command).await;
            steps.push((accepted, waiting(&desk, session), heard(&mut desk)));
        }
        let id = desk.ids(session, "drafts")[0].clone();
        let draft = json!({"type": "activate_draft", "id": id, "cmid": "d2", "wrap_up": true});
        // Automation does not ask for it, and a pause holds it.
        let automation = RequestCaller::Automation;
        assert!(!desk.ask_as(session, &automation, &draft).await);
        for paused in [true, false] {
            let pause = json!({"type": "set_paused", "paused": paused});
            assert!(desk.ask(session, &pause).await);
            let accepted = desk.ask(session, &draft).await;
            assert_eq!(accepted, !paused, "{session}");
            steps.push((accepted, waiting(&desk, session), heard(&mut desk)));
        }
        assert_eq!(
            waiting(&desk, session),
            ["text of d", "text of c", "text of b"]
        );
        assert!(desk.ids(session, "drafts").is_empty());
        seen.push(steps);
    }
    assert_eq!(seen[0], seen[1], "left is the Hub, right the actor");
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_wrap_up_that_is_not_stored_is_queued_nowhere() {
    let mut desk = Desk::new(PROVIDER).await;
    assert!(desk.ask(ACTOR, &submit("a")).await);
    desk.results();
    desk.fail(&[Fault::Before, Fault::Before]);
    assert!(!desk.ask(ACTOR, &message("b")).await);
    let refused = ("b".into(), CommandOutcome::Rejected, NOT_STORED.into());
    assert_eq!(desk.results(), [refused]);
    assert!(waiting(&desk, ACTOR).is_empty());
    assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");
    desk.host.shutdown().await.unwrap();
}
