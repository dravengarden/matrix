//! Prompts of an actor of which something is heard after the handler was done
//! with them: a return by the worker, or what the next process finds. The actor
//! alone decides about them, and an uncertain one never leaves again by itself.
use super::*;
use crate::{
    actor_runtime::tests::{Backend, Executor},
    server::claude_safety_tests::hub::{Gate, Transcripts},
    server::session_actor::{
        evidence::{Evidence, Sources},
        reports::Reports,
    },
    server::startup_tasks::lost_handoffs::LostHandoffs,
    session_rows as rows,
    store::{fixtures::TranscriptHome, parse_persisted_in_flight_state, persisted_in_flight_key},
};

pub(super) type Told = Reports<Backend, Executor>;

pub(super) async fn shown(directory: &Path, machine: &Machine) -> (Actors, Told) {
    shown_with(directory, machine, &Gate::default()).await
}

/// Nothing of the Machine is heard before the Hub knows its actors.
async fn shown_with(directory: &Path, machine: &Machine, gate: &Gate) -> (Actors, Told) {
    let (mut actors, told) = shown_apart(directory, machine, gate).await;
    machine.hold_events(false);
    actors.hub.reconnect(machine).await;
    (actors, told)
}

/// The Machine holds its events, and nobody has connected to it yet.
pub(super) async fn shown_apart(
    directory: &Path,
    machine: &Machine,
    gate: &Gate,
) -> (Actors, Told) {
    machine.hold_events(true);
    let hub = HubController::start_held(directory, machine, None, gate).await;
    let mut actors = Actors {
        host: home_of(directory, Some(hub.hub())).await,
        hub,
        stop: watch::channel(false).0,
        killed: watch::channel(false).0,
        tasks: Vec::new(),
    };
    let scope = "owner/session".to_owned();
    let told = Reports::new(actors.host.clone(), scope, actors.hub.hub());
    told.show_all().unwrap();
    actors.run();
    tokio::time::sleep(LANE_LOOKED).await;
    (actors, told)
}

/// Sessions whose transcript is in the ledger, as that of every actor will be.
struct InLedger {
    gate: Gate,
    _home: TranscriptHome,
}

async fn in_ledger(directory: &Path, machine: &Machine, sessions: &[&str]) -> InLedger {
    let hub = HubController::start(directory, machine).await;
    for session in sessions {
        hub.add_session_of(PROVIDER, session).await;
    }
    hub.end(End::Release).await;
    let url = format!("sqlite://{}", directory.join("matrix.sqlite").display());
    let store = crate::store::Store::connect(&url, directory.join("artifacts"));
    let store = store.await.unwrap();
    let home = TranscriptHome::new(&store).await;
    for session in sessions {
        home.take(&store, session, &[]).await;
    }
    let mut gate = Gate::default();
    gate.transcripts = Some(Transcripts {
        home: home.path(),
        ledger: home.ledger.clone(),
        record: Arc::new(home.ledger.clone()),
    });
    InLedger { gate, _home: home }
}

pub(super) fn listen(actors: &mut Actors, told: Told) {
    let stopped = actors.stop.subscribe();
    actors.tasks.push(tokio::spawn(told.run(stopped)));
}

pub(super) async fn until(what: &str, mut done: impl FnMut() -> bool) {
    // The Machine is asked for events again after up to 30 s.
    for _ in 0..3_000 {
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
pub(super) async fn nothing_in_the_hub(actors: &Actors) {
    let store = actors.hub.store();
    let rows = store.load_all().await.unwrap();
    let row = rows.iter().find(|row| row.meta.id == "s").unwrap();
    let own = (&row.queue, &row.drafts);
    assert!(own.0.is_empty() && own.1.is_empty(), "{own:?}");
}

pub(super) fn text(actors: &Actors, item: &str) -> Option<String> {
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
    let cases = [
        Return::Once,
        Return::Again,
        Return::Crash,
        Return::AfterTheTurn,
    ];
    let checks = cases.map(|case| async move {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let kept = in_ledger(directory.path(), &machine, &["s"]).await;
        let (mut actors, mut told) = shown_with(directory.path(), &machine, &kept.gate).await;
        begin(&actors.host, "s").await;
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
            (actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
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

        until("the session takes output again", || {
            actors.hub.hub().history_unavailable("s").is_none()
        })
        .await;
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
    });
    futures::future::join_all(checks).await;
}

/// Replace the state of the session's actor. Answers what was there.
fn overwrite(directory: &Path, session: &str, state: &[u8]) -> Vec<u8> {
    let db = crate::actor_ledger::Connection::open(directory.join("actors/home.sqlite3")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let actor = format!("session:{session}");
    let old = "SELECT state FROM actors WHERE actor=?1";
    let old = db.query_row(old, [&actor], |row| row.get(0)).unwrap();
    let new = "UPDATE actors SET state=?2 WHERE actor=?1";
    assert_eq!(db.execute(new, (&actor, state)).unwrap(), 1);
    old
}

/// Its worker repeats the return again and again. The other sessions of the
/// Machine hear nothing of it, and their connection stays.
#[tokio::test]
async fn an_actor_that_cannot_be_read_stops_no_other_session_of_its_machine() {
    for from_the_start in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let kept = in_ledger(directory.path(), &machine, &["s", "other"]).await;
        let (mut actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
        listen(&mut actors, told);
        begin(&actors.host, "s").await;
        give(&actors.host, "s", "client/a", &submit("a")).await;
        actors.stage("s", Some(Stage::Delivered)).await;
        actors.hub.submit("other", "x", "x").await;
        assert!(machine.wait_for(2).await, "{}", actors.hub.explain().await);
        until("everything is heard", || {
            machine.unread("s") + machine.unread("other") == 0
        })
        .await;
        let command = records(&actors).pop().expect("the prompt has a record");

        let good = overwrite(directory.path(), "s", b"no state");
        if from_the_start {
            actors.end(End::Crash).await;
            let told;
            (actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
            listen(&mut actors, told);
        }
        let connections = machine.connections();
        let asked = |session: &str| machine.replays().iter().filter(|id| *id == session).count();
        machine.return_prompt("s", &command, "a", "a");
        machine.say("s", "later", "after the return");
        for round in 0..3 {
            until("the return is asked for again", || asked("s") >= round).await;
            let began = tokio::time::Instant::now();
            machine.say("other", &format!("m{round}"), "from the other one");
            until("the other one is heard", || machine.unread("other") == 0).await;
            assert!(began.elapsed() < Duration::from_secs(5), "{round}");
        }
        assert_eq!(machine.unread("s"), 2, "acknowledged too early");
        assert_eq!(records(&actors), [command.as_str()]);
        assert!(actors.hub.hub().history_unavailable("s").is_some());
        assert_eq!(asked("other"), 0);

        overwrite(directory.path(), "s", &good);
        until("the return is settled", || machine.unread("s") == 0).await;
        assert_eq!(machine.connections(), connections, "{from_the_start}");
        assert_eq!(records(&actors), [""; 0]);
        let after = state(&actors.host, "s");
        assert_eq!((after.queue.len(), after.drafts.len()), (1, 0));
        assert_eq!(text(&actors, &after.queue[0].id).as_deref(), Some("a"));
        nothing_in_the_hub(&actors).await;
        assert_eq!(machine.settled().await.len(), 2, "sent again");
        actors.end(End::Release).await;
    }
}

/// How the Controller learns that a prompt of the Hub did not arrive.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Before {
    /// The worker returns it, and once more because nobody hears that the
    /// return was taken.
    Returned,
    /// The next process finds no trace.
    Lost,
}

/// The Hub sent it, and then the session moved, although its record was open.
#[tokio::test]
async fn a_prompt_the_hub_sent_before_the_actor_had_the_session_becomes_a_draft() {
    for case in [Before::Returned, Before::Lost] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let kept = in_ledger(directory.path(), &machine, &["s"]).await;
        let (mut actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
        listen(&mut actors, told);
        actors.hub.submit("s", "a", "a").await;
        assert!(machine.wait_for(1).await, "{}", actors.hub.explain().await);
        until("everything is heard", || machine.unread("s") == 0).await;
        let command = records(&actors).pop().expect("the prompt has a record");
        begin(&actors.host, "s").await;
        assert!(actors.hub.hub().is_actor_session("s"));
        match case {
            Before::Returned => {
                machine.lose_acks(true);
                machine.return_prompt("s", &command, "a", "a");
                until("the return is acknowledged in vain", || {
                    machine.lost_acks("s") > 0
                })
                .await;
                // The return alone frees the session.
                assert!(!actors.hub.hub().session_has_in_flight_prompt("s"));
                machine.lose_acks(false);
                // Otherwise the fake worker shows its turn as running again.
                machine.finish("s");
                actors.hub.reconnect(&machine).await;
                until("the return is settled", || machine.unread("s") == 0).await;
                assert!(!actors.hub.hub().session_has_in_flight_prompt("s"));
            }
            Before::Lost => {
                actors.end(End::Crash).await;
                machine.lose_workers();
                let told;
                (actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
                listen(&mut actors, told);
                settle(&actors).await;
            }
        }
        let after = state(&actors.host, "s");
        assert_eq!((after.queue.len(), after.drafts.len()), (0, 1), "{case:?}");
        let draft = &after.drafts[0];
        assert_eq!(
            (draft.cmid.as_deref(), draft.kind),
            (Some("a"), Kind::Recovery)
        );
        assert_eq!(text(&actors, &draft.id).as_deref(), Some("a"));
        assert_eq!(records(&actors), [""; 0], "{case:?}");
        nothing_in_the_hub(&actors).await;
        give(&actors.host, "s", "client/again", &drain()).await;
        settle(&actors).await;
        assert_eq!(machine.settled().await.len(), 1, "{case:?}: sent again");
        assert_eq!(state(&actors.host, "s").drafts.len(), 1, "{case:?}");
        actors.end(End::Release).await;
    }
}

/// The echo of the prompt may be in the output that the Machine still has.
#[tokio::test]
async fn an_open_prompt_waits_for_the_output_that_the_machine_keeps() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let kept = in_ledger(directory.path(), &machine, &["s"]).await;
    let (mut actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
    listen(&mut actors, told);
    begin(&actors.host, "s").await;
    give(&actors.host, "s", "client/a", &submit("a")).await;
    actors.stage("s", Some(Stage::Delivered)).await;
    until("everything is heard", || machine.unread("s") == 0).await;
    actors.end(End::Crash).await;
    machine.lose_workers();
    let (mut actors, told) = shown_with(directory.path(), &machine, &kept.gate).await;
    listen(&mut actors, told);
    let hub = actors.hub.hub();
    let prefix = crate::model::settings_keys::SESSION_OUTPUT_PAUSE_PREFIX;
    hub.set_setting(format!("{prefix}s"), json!({"worker-0": 99}));
    hub.restore_pause("s");
    assert!(hub.output_is_paused("s"));
    let before = (state(&actors.host, "s"), records(&actors));
    let mut evidence = Evidence::default();
    for _ in 0..20 {
        assert!(look(&actors, &mut evidence).await, "nothing is decided");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!((state(&actors.host, "s"), records(&actors)), before);
    actors.end(End::Release).await;
}

/// Whether anything is left to decide, for the Hub's prompts and the actors'.
pub(super) async fn look(actors: &Actors, evidence: &mut Evidence) -> bool {
    let router = &actors.hub.state().runtime_router;
    let settled = |id: &str| {
        let runtime = router.runtime(id);
        runtime.is_some_and(|runtime| runtime.inventory_settled())
    };
    look_if(actors, evidence, settled).await
}

/// `settled`: whether what the Machine reports now counts as all it has.
pub(super) async fn look_if(
    actors: &Actors,
    evidence: &mut Evidence,
    settled: impl Fn(&str) -> bool,
) -> bool {
    let app = actors.hub.state();
    let (store, router) = (app.store.as_ref(), &app.runtime_router);
    let hub = LostHandoffs::default()
        .settle(&app.hub, store, router, &settled)
        .await;
    assert_eq!(hub, None, "the Hub decides about a prompt of an actor");
    let sources = Sources {
        hub: &app.hub,
        store,
        router,
    };
    !evidence.settle(&sources, settled).await
}

/// The Hub has heard that the turn is over.
pub(super) async fn over(actors: &Actors) {
    until("the end is heard", || {
        actors.hub.hub().status("s") != Some(crate::core::Status::Busy)
    })
    .await;
}

pub(super) async fn settle(actors: &Actors) {
    let mut evidence = Evidence::default();
    for _ in 0..600 {
        if !look(actors, &mut evidence).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let hub = actors.hub.hub();
    let waits = (
        hub.session_runtime_reconciliation_pending("s"),
        hub.misses_output("s"),
        hub.holds_slot("s"),
        records(actors),
    );
    let explained = actors.hub.explain().await;
    panic!(
        "open: {waits:?} {:?}\n{explained}",
        state(&actors.host, "s")
    );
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
        (actors.hub.hub()).mark_session("s", crate::core::SessionMark::Moved);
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
