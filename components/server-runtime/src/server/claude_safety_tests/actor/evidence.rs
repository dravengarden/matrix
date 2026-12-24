//! Prompts of an actor of which something is heard after the handler was done
//! with them: a return by the worker, or what the next process finds. The actor
//! alone decides about them, and an uncertain one never leaves again by itself.
use super::*;
use crate::{
    actor_runtime::tests::{Backend, Executor},
    server::session_actor::{
        evidence::{Evidence, Sources},
        reports::Reports,
    },
    server::startup_tasks::lost_handoffs::LostHandoffs,
    session_rows as rows,
    store::{parse_persisted_in_flight_state, persisted_in_flight_key},
};

type Told = Reports<Backend, Executor>;

/// Nothing of the Machine is heard before the Hub knows its actors.
async fn shown(directory: &Path, machine: &Machine) -> (Actors, Told) {
    machine.hold_events(true);
    let hub = HubController::start(directory, machine).await;
    let mut actors = Actors {
        host: home_of(directory, Some(hub.hub())).await,
        hub,
        stop: watch::channel(false).0,
        tasks: Vec::new(),
    };
    let scope = "owner/session".to_owned();
    let told = Reports::new(actors.host.clone(), scope, actors.hub.hub());
    told.show_all().unwrap();
    actors.run();
    tokio::time::sleep(Duration::from_millis(300)).await;
    machine.hold_events(false);
    actors.hub.reconnect(machine).await;
    (actors, told)
}

fn listen(actors: &mut Actors, told: Told) {
    let stopped = actors.stop.subscribe();
    actors.tasks.push(tokio::spawn(told.run(stopped)));
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1_500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

/// The commands of the prompts in the Hub's in-flight records.
fn records(actors: &Actors) -> Vec<String> {
    let stored = actors.hub.hub().setting(&persisted_in_flight_key("s"));
    let state = parse_persisted_in_flight_state(stored.as_ref());
    let rows = state.prompts.into_iter();
    rows.map(|row| row.command_id).collect()
}

/// Neither rows nor drafts of the Hub's own.
async fn nothing_in_the_hub(actors: &Actors) {
    let store = actors.hub.store();
    let rows = store.load_all().await.unwrap();
    let row = rows.iter().find(|row| row.meta.id == "s").unwrap();
    let own = (&row.queue, &row.drafts);
    assert!(own.0.is_empty() && own.1.is_empty(), "{own:?}");
}

fn text(actors: &Actors, item: &str) -> Option<String> {
    let cas = actors.host.cas().clone();
    let json = (actors.host.ledger()).read(|db| rows::item(db, &cas, "s", item));
    let text: Text = serde_json::from_str(&json.unwrap()?).unwrap();
    Some(text.text)
}

/// What else happens to the return.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Return {
    Once,
    /// The worker repeats it, because its acknowledgement is lost.
    Again,
    /// The process ends before the actor has stored it.
    Crash,
    /// The worker stopped first, so the turn seemed over.
    AfterTheTurn,
}

#[tokio::test]
async fn a_prompt_returned_after_its_acceptance_goes_back_to_the_actor() {
    for case in [
        Return::Once,
        Return::Again,
        Return::Crash,
        Return::AfterTheTurn,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (mut actors, mut told) = shown(directory.path(), &machine).await;
        actors.add_session("s").await;
        give(&actors.host, "s", "client/a", &submit("a")).await;
        assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
        actors.stage("s", Some(Stage::Delivered)).await;
        until("everything is heard", || machine.unread("s") == 0).await;
        let command = records(&actors).pop().expect("the prompt has a record");

        machine.lose_acks(case == Return::Again);
        if case == Return::AfterTheTurn {
            let hub = actors.hub.hub();
            hub.set_status("s", crate::core::Status::Exited, None);
        }
        machine.return_prompt("s", &command, "a", "a");
        // Nobody brings the reports yet, so nothing is stored.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(machine.unread("s"), 1, "{case:?}: acknowledged too early");
        assert_eq!(records(&actors), [command.as_str()], "{case:?}");
        let sent = state(&actors.host, "s").sent.unwrap();
        assert_eq!(sent.stage, Stage::Delivered);
        if case == Return::Crash {
            drop(told);
            actors.end(End::Crash).await;
            (actors, told) = shown(directory.path(), &machine).await;
            assert_eq!(records(&actors), [command.as_str()], "{case:?}");
        }

        listen(&mut actors, told);
        // Its turn still runs for the fake worker, so it cannot leave at once.
        until("the actor has it back", || {
            state(&actors.host, "s").queue.len() == 1 && records(&actors).is_empty()
        })
        .await;
        if case == Return::Again {
            until("the return is acknowledged in vain", || {
                machine.lost_acks("s") > 0
            })
            .await;
            machine.lose_acks(false);
            actors.hub.reconnect(&machine).await;
        }
        until("the return is settled", || machine.unread("s") == 0).await;
        let after = state(&actors.host, "s");
        assert_eq!((after.queue.len(), after.drafts.len()), (1, 0), "{case:?}");
        let item = &after.queue[0];
        assert_eq!((item.cmid.as_deref(), item.kind), (Some("a"), Kind::Prompt));
        assert_eq!(item.origin, Some(Origin::Owner));
        assert_eq!(text(&actors, &item.id).as_deref(), Some("a"));
        nothing_in_the_hub(&actors).await;

        // It leaves once more, because it certainly did not arrive.
        machine.finish("s");
        let mut n = 0;
        while machine.delivered().len() < 2 && n < 20 {
            n += 1;
            give(&actors.host, "s", &format!("drain/{n}"), &drain()).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let sent = machine.settled().await;
        assert_eq!(sent.len(), 2, "{case:?}: {}", actors.hub.explain().await);
        assert_eq!((sent[1].id.as_str(), sent[1].text.as_str()), ("a", "a"));
        assert!(state(&actors.host, "s").queue.is_empty(), "{case:?}");
        actors.end(End::Release).await;
    }
}

/// Whether anything is left to decide, for the Hub's prompts and the actors'.
async fn look(actors: &Actors, evidence: &mut Evidence) -> bool {
    let app = actors.hub.state();
    let settled = |id: &str| {
        let runtime = app.runtime_router.runtime(id);
        runtime.is_some_and(|runtime| runtime.inventory_settled())
    };
    let (store, router) = (app.store.as_ref(), &app.runtime_router);
    let hub = LostHandoffs::default()
        .settle(&app.hub, store, router, settled)
        .await;
    assert_eq!(hub, None, "the Hub decides about a prompt of an actor");
    let sources = Sources {
        hub: &app.hub,
        store,
        router,
    };
    !evidence.settle(&sources, settled).await
}

async fn settle(actors: &Actors) {
    let mut evidence = Evidence::default();
    for _ in 0..200 {
        if !look(actors, &mut evidence).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("still open: {:?}", state(&actors.host, "s"));
}

#[tokio::test]
async fn a_prompt_of_an_earlier_process_stays_with_the_actor() {
    for (at, how) in [
        (At::Waiting, End::Crash),
        (At::Written, End::Crash),
        (At::Written, End::Release),
        (At::Accepted, End::Crash),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let (mut actors, told) = shown(directory.path(), &machine).await;
        listen(&mut actors, told);
        actors.add_session("s").await;
        cut(actors, &machine, at, how).await;
        let left = machine.delivered().len();
        // Of an accepted one the agent shows nothing before its worker is gone.
        machine.lose_workers();
        let (mut actors, told) = shown(directory.path(), &machine).await;
        listen(&mut actors, told);
        settle(&actors).await;
        let after = state(&actors.host, "s");
        assert!(
            after.sent.is_none() && after.flight.free(),
            "{at:?} {how:?}"
        );
        assert_eq!((after.queue.len(), after.drafts.len()), (0, 1), "{at:?}");
        let draft = &after.drafts[0];
        assert_eq!(draft.kind, Kind::Recovery, "{at:?}");
        assert_eq!(text(&actors, &draft.id).as_deref(), Some("a"));
        assert_eq!(records(&actors), [""; 0], "{at:?}");
        nothing_in_the_hub(&actors).await;
        give(&actors.host, "s", "client/again", &drain()).await;
        settle(&actors).await;
        assert_eq!(machine.settled().await.len(), left, "{at:?}: sent again");
        assert_eq!(state(&actors.host, "s").drafts.len(), 1);
        actors.end(End::Release).await;
    }
}

/// The worker had it all along. Its turn ends while no process listens, or in
/// front of the next one.
#[tokio::test]
async fn the_next_process_finds_that_a_prompt_arrived() {
    for before in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let actors = Actors::start(directory.path(), &machine).await;
        actors.add_session("s").await;
        // The Controller hears neither the acceptance nor the echo.
        machine.hold_events(true);
        give(&actors.host, "s", "client/a", &submit("a")).await;
        assert!(machine.wait_for(1).await);
        actors.end(End::Crash).await;
        if before {
            machine.finish("s");
        }
        let (mut actors, told) = shown(directory.path(), &machine).await;
        listen(&mut actors, told);
        if !before {
            actors.stage("s", Some(Stage::Delivered)).await;
            let mut evidence = Evidence::default();
            look(&actors, &mut evidence).await;
            assert!(!state(&actors.host, "s").flight.free(), "its turn runs");
            machine.finish("s");
        }
        actors.stage("s", None).await;
        settle(&actors).await;
        // Nobody waits for the report of the status.
        until("the actor hears that its worker is idle", || {
            state(&actors.host, "s").status == Status::Running
        })
        .await;
        let after = state(&actors.host, "s");
        assert!(after.flight.free(), "{before}");
        assert_eq!((after.queue.len(), after.drafts.len()), (0, 0), "{before}");
        assert_eq!(after.status, Status::Running, "{before}");
        assert_eq!(records(&actors), [""; 0]);
        nothing_in_the_hub(&actors).await;
        assert_eq!(machine.settled().await.len(), 1, "{before}: sent again");
        actors.end(End::Release).await;
    }
}
