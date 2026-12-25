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
