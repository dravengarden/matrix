//! Sessions whose transcript is in the ledger, with a whole Controller around
//! them. `moved` has moved and `other` has not: Claude sessions cannot move.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use super::hub::{Gate, HubController, Transcripts};
use super::machine::Machine;
use super::{Controller as _, End};
use crate::actor_ledger::Ledger;
use crate::core::Event;
use crate::product_auth::ProductPrincipal;
use crate::server::background_jobs::moved_lane::{Answer, Record};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::session_trash;
use crate::store::fixtures::TranscriptHome;
use crate::transcript::record::{Commit, StoredSession};

const WORKS: u8 = 0;
const FAILS: u8 = 1;
/// Rows are stored, but no position of a worker.
const FAILS_POSITIONS: u8 = 2;

/// Its default account is not retired, as those of the large providers are.
const PROVIDER: &str = "matrix-pi-openai";
const MOVED: &str = "moved";
const OTHER: &str = "other";

struct Failing(Ledger, Arc<AtomicU8>);

impl Record for Failing {
    fn load(&self, session_id: String) -> Answer<Option<StoredSession>> {
        self.0.load(session_id)
    }

    fn commit(&self, commit: Arc<Commit>) -> Answer<()> {
        let positions = commit.sessions.iter().any(|one| !one.positions.is_empty());
        match self.1.load(Ordering::SeqCst) {
            FAILS => Box::pin(async { anyhow::bail!("the disk is full") }),
            FAILS_POSITIONS if positions => Box::pin(async { anyhow::bail!("not this one") }),
            _ => self.0.commit(commit),
        }
    }
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..1_500 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

struct Scene {
    directory: tempfile::TempDir,
    machine: Machine,
    gate: Gate,
    mode: Arc<AtomicU8>,
    home: TranscriptHome,
    controller: HubController,
}

impl Scene {
    /// Both sessions had one turn, and then one of them moved while no
    /// Controller ran.
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = HubController::start(directory.path(), &machine).await;
        for (n, session) in [MOVED, OTHER].into_iter().enumerate() {
            controller.add_session_of(PROVIDER, session).await;
            controller.submit(session, session, "first").await;
            assert!(
                machine.wait_for(n + 1).await,
                "{}",
                controller.explain().await
            );
            machine.finish(session);
            until("its events are taken", async || {
                machine.unread(session) == 0
            })
            .await;
        }
        let taken = machine.last_seq(MOVED);
        controller.end(End::Release).await;

        let url = format!(
            "sqlite://{}",
            directory.path().join("matrix.sqlite").display()
        );
        let store = crate::store::Store::connect(&url, directory.path().join("artifacts"));
        let store = store.await.unwrap();
        let home = TranscriptHome::new(&store).await;
        home.take(&store, MOVED, &[("worker-0", taken)]).await;
        drop(store);
        let mode = Arc::new(AtomicU8::new(WORKS));
        let mut gate = Gate::default();
        gate.transcripts = Some(Transcripts {
            home: home.path(),
            record: Arc::new(Failing(home.ledger.clone(), mode.clone())),
        });
        let controller = HubController::start_held(directory.path(), &machine, None, &gate).await;
        assert!(controller.hub().output_is_in_ledger(MOVED));
        assert!(!controller.hub().output_is_in_ledger(OTHER));
        Self {
            directory,
            machine,
            gate,
            mode,
            home,
            controller,
        }
    }

    fn mode(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    async fn crash(self) -> Self {
        self.controller.end(End::Crash).await;
        let path = self.directory.path();
        let controller = HubController::start_held(path, &self.machine, None, &self.gate).await;
        Self { controller, ..self }
    }

    async fn taken(&self, session: &str) {
        let taken = async || self.machine.unread(session) == 0;
        until("every event is acknowledged", taken).await;
    }

    /// How often `text` is in the stored transcript.
    async fn stored(&self, session: &str, text: &str) -> usize {
        let store = self.controller.store();
        let tail = store.load_restore_tail(session, 1_000).await.unwrap();
        let has = |event: &Event| matches!(event, Event::Update { update } if update["content"]["text"] == text);
        tail.events.iter().filter(|row| has(&row.event)).count()
    }

    fn queued(&self, session: &str) -> usize {
        let rows = self.controller.hub().queue_and_drafts(session, |_| true);
        rows.unwrap().0.len()
    }
}

#[tokio::test]
async fn a_failing_ledger_stops_the_moved_session_and_no_other() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    controller.submit(MOVED, "second", "second").await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    scene.taken(MOVED).await;

    let connections = machine.connections();
    scene.mode(FAILS);
    machine.say(MOVED, "a", "from the moved one");
    machine.say(OTHER, "b", "from the other one");
    scene.taken(OTHER).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(machine.unread(MOVED), 1, "not stored, so not acknowledged");
    assert_eq!(scene.stored(MOVED, "from the moved one").await, 0);
    assert_eq!(scene.stored(OTHER, "from the other one").await, 1);
    controller.submit(OTHER, "third", "third").await;
    assert!(machine.wait_for(4).await, "{}", controller.explain().await);

    scene.mode(WORKS);
    scene.taken(MOVED).await;
    assert_eq!(scene.stored(MOVED, "from the moved one").await, 1);
    assert_eq!(machine.connections(), connections, "no session reconnects");
    assert_eq!(machine.settled().await.len(), 4);
    assert_eq!(machine.launches(), 2, "no worker starts anew");
}

#[tokio::test]
async fn what_a_crash_lost_comes_again_once() {
    let mut scene = Scene::new().await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    scene.taken(MOVED).await;
    scene.machine.say(MOVED, "a", "stored");
    scene.taken(MOVED).await;
    scene.mode(FAILS);
    scene.machine.say(MOVED, "b", "lost");
    let hub = scene.controller.hub();
    until("the Hub shows it", async || {
        let (log, _) = hub.snapshot(MOVED).unwrap();
        log.iter().any(|row| {
            matches!(&row.event, Event::Update { update } if update["content"]["text"] == "lost")
        })
    })
    .await;

    scene = scene.crash().await;
    scene.mode(WORKS);
    scene.taken(MOVED).await;
    for text in ["stored", "lost"] {
        assert_eq!(scene.stored(MOVED, text).await, 1, "{text}");
    }
    assert_eq!(scene.machine.settled().await.len(), 3);
    assert_eq!(scene.machine.launches(), 2);
    assert!(!scene.controller.hub().output_is_held(MOVED));
}

/// The queue row of a returned prompt is saved, and the Controller stops
/// before the Machine hears that the event was taken. The queue sends the
/// prompt again, and then the event comes once more, over a new connection.
/// If the Controller has not heard by then that the second dispatch `arrived`,
/// it keeps the prompt as a draft too, as after any lost connection. Only the
/// owner can send that.
async fn a_return_comes_again_after_the_second_dispatch(session: &str, arrived: bool) {
    let mut scene = Scene::new().await;
    scene.machine.lose_prompts(true);
    scene
        .controller
        .submit(session, "owner", "from the owner")
        .await;
    until("the prompt is on its way", async || {
        scene.machine.lost_prompt().is_some()
    })
    .await;
    scene.machine.lose_prompts(false);
    scene.gate.open(false);
    if session == MOVED {
        scene.mode(FAILS_POSITIONS);
    } else {
        scene.machine.lose_acks(true);
    }
    let command = scene.machine.lost_prompt().unwrap();
    scene
        .machine
        .return_prompt(session, &command, "owner", "from the owner");
    until(
        "the prompt is saved and leaves the queue again",
        async || scene.gate.left("owner") == 2,
    )
    .await;
    assert_eq!(scene.machine.unread(session), 1);

    // The event is not there yet when the queue goes on.
    scene.machine.hold_events(true);
    scene.machine.answer_commands(arrived);
    scene = scene.crash().await;
    until("the queue goes on", async || scene.gate.left("owner") == 3).await;
    scene.gate.open(true);
    assert!(
        scene.machine.wait_for(3).await,
        "{}",
        scene.controller.explain().await
    );
    // Time for the answer.
    assert_eq!(scene.machine.settled().await.len(), 3);
    scene.machine.hold_events(false);
    scene.machine.lose_acks(false);
    scene.mode(WORKS);
    scene.controller.reconnect(&scene.machine).await;
    scene.taken(session).await;
    let delivered = scene.machine.settled().await;
    let queue = scene.controller.hub().queue_and_drafts(session, |_| true);
    let state = format!(
        "{queue:?}\nleft {}\n{delivered:?}\n{}\n{:#?}",
        scene.gate.left("owner"),
        scene.controller.explain().await,
        scene.machine.frames(),
    );
    assert_eq!(scene.queued(session), 0, "not pulled back: {state}");
    let drafts = scene.controller.drafts(session);
    assert_eq!(drafts, usize::from(!arrived), "{state}");
    assert_eq!(delivered.len(), 3, "no second dispatch: {state}");
    assert!(!scene.controller.hub().output_is_held(session));
}

#[tokio::test]
async fn a_return_that_comes_again_does_not_touch_the_second_dispatch() {
    a_return_comes_again_after_the_second_dispatch(MOVED, true).await;
}

#[tokio::test]
async fn nor_does_it_for_a_session_in_the_main_store() {
    a_return_comes_again_after_the_second_dispatch(OTHER, true).await;
}

#[tokio::test]
async fn nor_when_the_second_dispatch_was_not_answered() {
    a_return_comes_again_after_the_second_dispatch(MOVED, false).await;
}

#[tokio::test]
async fn nor_when_it_was_not_answered_in_the_main_store() {
    a_return_comes_again_after_the_second_dispatch(OTHER, false).await;
}

/// A held session does nothing by itself, whatever it is asked.
#[tokio::test]
async fn a_held_session_sends_nothing_and_starts_nothing() {
    let mut scene = Scene::new().await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    scene.taken(MOVED).await;
    // One event is lost for good, so the next one does not follow.
    scene.machine.hold_events(true);
    scene.machine.say(MOVED, "a", "lost");
    scene.machine.lose_last_event(MOVED);
    scene.machine.hold_events(false);
    scene.machine.say(MOVED, "b", "later");
    let hub = scene.controller.hub();
    until("the gap is seen", async || hub.output_is_held(MOVED)).await;

    let commands = scene.machine.commands().len();
    scene.controller.submit(MOVED, "third", "third").await;
    scene.machine.finish(MOVED);
    assert_eq!(scene.machine.settled().await.len(), 3);
    assert_eq!(scene.queued(MOVED), 1, "the prompt is kept");
    assert_eq!(scene.machine.commands().len(), commands);
    scene.controller.reconnect(&scene.machine).await;
    scene.controller.submit(OTHER, "fourth", "fourth").await;
    assert!(scene.machine.wait_for(4).await, "the other one goes on");
    assert_eq!(scene.machine.settled().await.len(), 4);
    assert_eq!(scene.machine.launches(), 2);

    // A restart reads the ledger, finds the same gap and holds it again.
    scene = scene.crash().await;
    let hub = scene.controller.hub();
    until("the gap is seen again", async || hub.output_is_held(MOVED)).await;
    assert_eq!(scene.machine.settled().await.len(), 4);
    assert_eq!(scene.machine.launches(), 2);
    assert_eq!(scene.stored(MOVED, "later").await, 0);
}

fn owner() -> ProductPrincipal {
    ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    }
}

/// What ends or copies a session waits for its rows, and is refused when they
/// do not come. The other session is not affected.
#[tokio::test]
async fn nothing_ends_or_copies_a_session_before_its_rows_are_applied() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    let (state, hub, store) = (controller.state(), controller.hub(), controller.store());
    let principal = owner();
    let trash =
        async |id: &str| session_trash::trash(state, &principal, &[], &[id.to_owned()]).await;
    for session in [MOVED, OTHER] {
        assert!(hub.ensure_resident(session, "test").await.unwrap());
    }
    scene.mode(FAILS);
    machine.say(MOVED, "a", "the last words");
    until("the Hub has it", async || {
        let (log, _) = hub.snapshot(MOVED).unwrap();
        log.iter().any(|row| {
            matches!(&row.event, Event::Update { update }
                if update["content"]["text"] == "the last words")
        })
    })
    .await;

    let (copied, cleared) = {
        let (_, copied, _guard) = hub.pin_and_freeze_source(MOVED, None).unwrap();
        let copied = copied.unwrap().await.unwrap();
        drop(_guard);
        let (cleared, _) = hub.begin_clear_conversation(MOVED).unwrap().unwrap();
        let cleared = cleared.await.unwrap();
        hub.end_clear_conversation(MOVED);
        (copied, cleared)
    };
    assert!(copied.is_err(), "no fork: {copied:?}");
    assert!(cleared.is_err(), "no Clear: {cleared:?}");
    assert!(trash(MOVED).await.is_err());
    assert!(!hub.session_is_trashed(MOVED));
    trash(OTHER).await.unwrap();
    assert!(hub.session_is_trashed(OTHER));
    let passed = hub.store_barrier_for(&[OTHER.to_owned()]).unwrap();
    assert!(passed.await.unwrap().unwrap(), "no wait for the ledger");

    // A deletion waits in the queue until the ledger works again.
    session_trash::delete_now(state, MOVED).unwrap();
    let deleted = "SELECT CAST(next_seq AS TEXT) FROM sessions \
                   WHERE id = 'moved' AND deleted_at_ms IS NOT NULL";
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(store.texts(deleted).await.is_empty());
    scene.mode(WORKS);
    until("it is deleted", async || {
        !store.texts(deleted).await.is_empty()
    })
    .await;
    let ledger = scene.home.ledger.load(MOVED.to_owned()).await.unwrap();
    let end = ledger.unwrap().next_seq.to_string();
    assert_eq!(store.texts(deleted).await, [end], "after its last rows");
}

#[tokio::test]
async fn a_held_session_can_be_neither_trashed_nor_deleted() {
    let scene = Scene::new().await;
    let (state, hub) = (scene.controller.state(), scene.controller.hub());
    assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
    hub.hold_output(MOVED, "a test");
    let principal = owner();
    let trashed = session_trash::trash(state, &principal, &[], &[MOVED.to_owned()]).await;
    assert!(trashed.is_err());
    assert!(session_trash::delete_now(state, MOVED).is_err());
    assert!(hub.session_info(MOVED).is_some());
}
