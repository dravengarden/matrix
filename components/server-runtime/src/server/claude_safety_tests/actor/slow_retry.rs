//! The slow retry of a refused notice at an actor, with the real maintenance loop. The
//! tests end its hour early.
use super::{
    super::not_stored::refuse_records,
    notices::{NOTICE, tell},
    *,
};
use crate::{actor_ledger::PromptPayer, core::wait_reason::NOT_STORED};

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
    refuse(&actors, machine, why).await;
    actors
}

async fn refuse(actors: &Actors, machine: &Machine, why: &'static str) {
    machine.refuse_prompts(Some(why));
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    tokio::time::sleep(ROUNDS).await;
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
    let id = state(&actors.host, "s").queue[0].id.clone();
    let rule = Rule::SendNow {
        id,
        by: Origin::Owner,
        command: None,
    };
    give(&actors.host, "s", "go on", &decide(rule, None)).await;
    assert!(machine.wait_for(1).await);
    actors.stage("s", Some(Stage::Delivered)).await;
    hour(&actors).await;
    assert_eq!(machine.settled().await.len(), 1);
    actors.end(End::Release).await;
}

/// Automatic prompts are held while the notice waits for its hour. No hour offers it or
/// uses up a try, also not behind a person's prompt that passes. After the release it has
/// its hour before it, as before, and leaves once.
#[tokio::test]
async fn a_refused_notice_waits_for_the_owner_and_keeps_its_tries() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = storms::guarded(directory.path(), &machine).await;
    refuse(&actors, &machine, "the worker takes no prompt").await;
    // The refused one is paid as well.
    storms::sent_before(&actors, storms::PROMPTS - 1).await;
    let hold = storms::held(&actors).pop().unwrap();
    let shown = || {
        let info = actors.hub.hub().session_info("s").unwrap();
        info.meta.prompts_held_mark
    };
    let held = || shown().is_some();
    storms::until(&actors, "the clients hear of the hold", held).await;
    machine.refuse_prompts(None);
    storms::person_submits(&actors.host, "mine").await;
    let mine = || machine.delivered().iter().any(|it| it.id == "mine");
    storms::until(&actors, "the person's prompt arrives", mine).await;
    machine.finish("s");
    actors.stage("s", None).await;
    let offered = offers(&actors);
    for _ in 0..12 {
        hour(&actors).await;
    }
    assert_eq!(offers(&actors), offered, "offered while it is held");
    assert_eq!(machine.settled().await.len(), 1);

    let account = actors.hub.hub().session_account("s");
    let payer = PromptPayer::new("session:s".to_owned(), account);
    (actors.host.release_prompts(payer, vec![hold.id])).unwrap();
    // The last end of the waits is over: from now on the wait is a whole hour again.
    let source = &actors.hub.state().session_maintenance.actors;
    source.begin_slow_waits();
    let sql = "UPDATE guard_balances SET at_ms=at_ms-30000 WHERE source IN ('prompts','left')";
    let ledger = actors.host.ledger();
    let later =
        ledger.core::<SessionTables, _>(WriteClass::Control, move |tx| Ok(tx.execute(sql, [])?));
    later.await.unwrap();
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(offers(&actors), offered, "before its hour");
    assert_eq!(shown(), None, "the clients hear of the release");
    hour(&actors).await;
    assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    hour(&actors).await;
    assert_eq!(machine.settled().await.len(), 2);
    actors.end(End::Release).await;
}

/// Nothing holds the automatic prompts. A person's prompt passes the refused notice, is
/// no try of it, and the notice leaves after its hour.
#[tokio::test]
async fn a_person_does_not_wait_behind_a_refused_notice() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = storms::guarded(directory.path(), &machine).await;
    refuse(&actors, &machine, "the worker takes no prompt").await;
    machine.refuse_prompts(None);
    storms::person_submits(&actors.host, "mine").await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    assert_eq!(machine.delivered()[0].id, "mine");
    actors.stage("s", Some(Stage::Delivered)).await;
    machine.finish("s");
    actors.stage("s", None).await;
    tokio::time::sleep(ROUNDS).await;
    let kept = state(&actors.host, "s");
    assert!(!kept.returned_head().unwrap().passes);
    assert_eq!((offers(&actors), machine.settled().await.len()), (2, 1));
    hour(&actors).await;
    let left = machine.wait_for(2).await;
    let now = state(&actors.host, "s");
    assert!(left, "{now:?}\n{}", actors.hub.explain().await);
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

/// Who says first that a prompt to Claude did not leave.
enum First {
    /// The lane, which offers no prompt of Claude to the dispatcher.
    Lane,
    /// The dispatcher, as it will once the lane offers them. The answer of the lane is
    /// then late.
    Dispatcher,
}

/// The Hub does not repeat a refusal of the dispatcher for a session of Claude, however
/// long it waits. So its actor is not asked either, and no worker starts for it.
async fn a_refused_notice_to_claude(first: First) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.hub.add_session("s").await;
    let of_claude = Command::Begin {
        identity: Identity {
            counts_restarts: true,
            ..Identity::default()
        },
        status: Status::Exited,
        settings: Settings::default(),
    };
    give(&actors.host, "s", "begin", &of_claude).await;
    maintain(&actors);
    let places = actors.hub.hub().dispatch_places();
    let all = u32::try_from(places.available_permits()).unwrap();
    // The lane answers nothing before it has a place.
    let taken = match first {
        First::Lane => None,
        First::Dispatcher => Some(places.acquire_many(all).await.unwrap()),
    };
    give(&actors.host, "s", "tell", &tell(NOTICE)).await;
    give(&actors.host, "s", "drain", &drain()).await;
    if matches!(first, First::Lane) {
        let answered = async {
            while state(&actors.host, "s").sent.is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let answered = tokio::time::timeout(Duration::from_secs(30), answered);
        answered.await.expect("the lane answers");
    }
    let epoch = offers(&actors);
    let returned = Rule::Returned {
        epoch,
        keeps_request: false,
        passes: false,
        reason: Some("P10 admission frozen for deliver".into()),
    };
    let told = try_give(&actors.host, "s", "refused", &decide(returned, None)).await;
    match first {
        First::Lane => {
            let late = told.unwrap_err().to_string();
            assert_eq!(late, "the session refused: NotCurrent");
        }
        First::Dispatcher => told.unwrap(),
    }
    drop(taken);
    let refused = || {
        let kept = state(&actors.host, "s");
        assert!(kept.sent.is_none(), "it leaves");
        assert!(!kept.returned_head().unwrap().passes);
    };
    refused();
    tokio::time::sleep(ROUNDS).await;
    for _ in 0..3 {
        hour(&actors).await;
    }
    assert_eq!(offers(&actors), epoch, "offered again");
    refused();
    // When the queue goes on, it is still offered, as it always was there.
    let goes_on = Rule::Drain {
        by: Drain::Automatic,
        row: None,
        revive: true,
    };
    give(&actors.host, "s", "goes on", &decide(goes_on, None)).await;
    assert_eq!(offers(&actors), epoch + 1, "the queue goes on");
    assert!(machine.settled().await.is_empty());
    assert!(machine.asked_to_start().is_empty(), "a worker was started");
    actors.end(End::Release).await;
}

#[tokio::test]
async fn a_notice_to_claude_that_the_lane_refused_gets_no_slow_try() {
    a_refused_notice_to_claude(First::Lane).await;
}

#[tokio::test]
async fn a_notice_to_claude_that_the_dispatcher_refused_gets_no_slow_try() {
    a_refused_notice_to_claude(First::Dispatcher).await;
}

/// The store took no record of what a person typed, so it did not leave. The session says
/// so, and after an hour the prompt leaves by itself, once.
#[tokio::test]
async fn a_prompt_that_was_not_recorded_gets_a_slow_try() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start(directory.path(), &machine).await;
    actors.add_session("s").await;
    maintain(&actors);
    let store = actors.hub.store();
    refuse_records(&store, true).await;
    give(&actors.host, "s", "typed", &submit("typed")).await;
    give(&actors.host, "s", "drain", &drain()).await;
    tokio::time::sleep(ROUNDS).await;
    let shown = || {
        actors
            .hub
            .hub()
            .session_info("s")
            .unwrap()
            .meta
            .resource_wait
    };
    let kept = state(&actors.host, "s");
    assert_eq!(shown().as_deref(), Some(NOT_STORED), "{kept:?}");
    refuse_records(&store, false).await;
    tokio::time::sleep(ROUNDS).await;
    assert!(machine.settled().await.is_empty(), "before its hour");
    hour(&actors).await;
    assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
    actors.stage("s", Some(Stage::Delivered)).await;
    hour(&actors).await;
    assert_eq!(machine.settled().await.len(), 1);
    assert_eq!(shown(), None);
    actors.end(End::Release).await;
}
