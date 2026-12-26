//! The wakeups that agents ask for, in an actor.
use super::{
    evidence::{listen, shown},
    *,
};

/// The worker repeats the request to the next Controller, because nobody
/// acknowledged it. Its wakeup has been sent by then.
#[tokio::test]
async fn a_request_that_is_repeated_after_its_wakeup_arms_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = shown(directory.path(), &machine).await;
    actors.add_session("s").await;
    (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
    maintain(&actors);
    listen(&mut actors, told);
    give(&actors.host, "s", "work", &submit("a")).await;
    assert!(machine.wait_for(1).await);
    machine.settled().await;
    machine.lose_acks(true);
    machine.ask_wakeup("s", "go on");
    machine.settled().await;
    let armed = state(&actors.host, "s").wakeup.unwrap();
    let (id, at_ms) = (armed.id, armed.at_ms);
    let cmid = format!("__wake__s-{at_ms}");
    let due = decide(Rule::WakeupDue { id, at_ms, cmid }, None);
    give(&actors.host, "s", "due", &due).await;
    assert_eq!(state(&actors.host, "s").wakeup, None);
    actors.end(End::Crash).await;

    machine.lose_acks(false);
    let (mut actors, told) = shown(directory.path(), &machine).await;
    maintain(&actors);
    listen(&mut actors, told);
    machine.settled().await;
    let state = state(&actors.host, "s");
    assert_eq!((state.wakeup, state.unattended), (None, 1));
    assert!(state.asked.is_some());
    actors.end(End::Release).await;
}

/// The same for a session whose wakeup an actor has. Its agent wakes itself, so
/// the wakeup ends without a prompt, and the session says so.
#[tokio::test]
async fn a_stored_wakeup_of_claude_is_retired_in_the_actor() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let (mut actors, told) = shown(directory.path(), &machine).await;
    actors.hub.add_session("claude").await;
    begin(&actors.host, "claude").await;
    actors.add_session("other").await;
    for session in ["claude", "other"] {
        (actors.hub.hub()).mark_session(session, crate::core::SessionMark::Moved);
    }
    maintain(&actors);
    listen(&mut actors, told);
    for session in ["claude", "other"] {
        let (id, at_ms) = (
            format!("w-{session}"),
            chrono::Utc::now().timestamp_millis(),
        );
        let asked = None;
        let arm = decide(Rule::ArmWakeup { id, at_ms, asked }, Some("go on"));
        give(&actors.host, session, "arm", &arm).await;
    }
    let after = crate::core::WORKERS_BACK_MS + 5_000;
    tokio::time::sleep(Duration::from_millis(after.unsigned_abs())).await;
    // That of the other one became its prompt.
    let other = state(&actors.host, "other");
    assert_eq!((other.wakeup, other.unattended), (None, 1));
    let sent = machine.settled().await;
    let of_claude = sent.iter().any(|sent| sent.session == "claude");
    assert!(!of_claude, "{}", actors.hub.explain().await);
    let ended = state(&actors.host, "claude");
    assert_eq!((ended.wakeup, ended.unattended), (None, 0));
    assert!(ended.queue.is_empty() && ended.sent.is_none());
    let hub = actors.hub.hub();
    assert_eq!(super::super::wakeups::told(&hub, "claude"), 1);
    drop(hub);
    actors.end(End::Release).await;
}
