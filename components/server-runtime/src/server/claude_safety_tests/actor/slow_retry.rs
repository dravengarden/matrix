//! The slow retry of a refused notice at an actor, with the real maintenance loop. The
//! tests end its hour early.
use super::{
    notices::{NOTICE, tell},
    *,
};

/// Several rounds of maintenance.
const ROUNDS: Duration = Duration::from_secs(5);

async fn hour(actors: &Actors) {
    let source = &actors.hub.state().session_maintenance.actors;
    source.end_slow_waits();
    tokio::time::sleep(ROUNDS).await;
}

/// The Machine refused the notice, and maintenance has seen that.
async fn refused(directory: &std::path::Path, machine: &Machine, why: &'static str) -> Actors {
    let actors = Actors::start(directory, machine).await;
    actors.add_session("s").await;
    maintain(&actors);
    machine.refuse_prompts(Some(why));
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    tokio::time::sleep(ROUNDS).await;
    actors
}

fn offers(actors: &Actors) -> u64 {
    state(&actors.host, "s").flight.epoch
}

/// Ten tries and no more, each only after its hour; then the queue still goes on by
/// itself for a person, and the notice leaves once.
#[tokio::test]
async fn a_refused_notice_gets_ten_slow_tries_and_leaves_once() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = refused(directory.path(), &machine, "the worker takes no prompt").await;
    assert_eq!(offers(&actors), 1, "before its hour");
    for hours in 1..=12 {
        hour(&actors).await;
        assert_eq!(offers(&actors), 1 + hours.min(10), "after {hours} hours");
    }
    assert!(machine.settled().await.is_empty());
    machine.refuse_prompts(None);
    let rule = Rule::Drain {
        by: Drain::Requested,
        row: None,
        revive: true,
    };
    give(&actors.host, "s", "go on", &decide(rule, None)).await;
    assert!(machine.wait_for(1).await);
    actors.stage("s", Some(Stage::Delivered)).await;
    hour(&actors).await;
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// The worker is well again and nobody says so. After a restart the hour begins anew.
#[tokio::test]
async fn a_slow_try_lets_a_refused_notice_leave_once() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = refused(directory.path(), &machine, "the worker takes no prompt").await;
    machine.refuse_prompts(None);
    actors.end(End::Crash).await;
    let actors = Actors::start(directory.path(), &machine).await;
    maintain(&actors);
    tokio::time::sleep(ROUNDS).await;
    assert!(machine.settled().await.is_empty(), "sent by a restart");
    hour(&actors).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    hour(&actors).await;
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// The agent may have it, so there is nothing to try again.
#[tokio::test]
async fn an_unclear_refusal_gets_no_slow_try() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let why = "delivery_ambiguous: the worker changed";
    let actors = refused(directory.path(), &machine, why).await;
    machine.refuse_prompts(None);
    for _ in 0..3 {
        hour(&actors).await;
    }
    assert_eq!(offers(&actors), 1);
    assert_eq!(machine.settled().await.len(), 1, "sent again");
    actors.end(End::Release).await;
}

/// The Hub does not repeat a refusal of the dispatcher for a session of Claude, however
/// long it waits. So its actor is not asked either, and no worker starts for it.
#[tokio::test]
async fn a_refused_notice_to_claude_gets_no_slow_try() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.hub.add_session("s").await;
    begin(&actors.host, "s").await;
    maintain(&actors);
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    // The lane sends nothing for Claude yet, so the test says how it ended.
    let epoch = offers(&actors);
    let returned = Rule::Returned {
        epoch,
        keeps_request: false,
        passes: false,
        reason: Some("P10 admission frozen for deliver".into()),
    };
    give(&actors.host, "s", "refused", &decide(returned, None)).await;
    let kept = state(&actors.host, "s");
    assert!(!kept.returned_head().unwrap().passes);
    tokio::time::sleep(ROUNDS).await;
    for _ in 0..3 {
        hour(&actors).await;
    }
    assert_eq!(offers(&actors), epoch, "offered again");
    assert!(machine.settled().await.is_empty());
    assert!(machine.asked_to_start().is_empty(), "a worker was started");
    actors.end(End::Release).await;
}
