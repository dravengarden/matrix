//! Sessions whose transcript is in the ledger, with a whole Controller around
//! them. `moved` has moved and `other` has not: Claude sessions cannot move.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use super::hub::{Gate, HubController, Transcripts};
use super::machine::Machine;
use super::{Controller as _, End};
use crate::actor_ledger::Ledger;
use crate::core::{
    Event, OUTPUT_LOST, OUTPUT_NOT_REPEATED as NOT_REPEATED, OUTPUT_NOT_STORED as NOT_STORED,
    Outbound, Status,
};
use crate::product_auth::ProductPrincipal;
use crate::prompt_origin::RequestCaller;
use crate::server::background_jobs::moved_lane::{Answer, Record};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::{client_commands, session_reclaim, session_trash};
use crate::store::fixtures::TranscriptHome;
use crate::transcript::record::{Commit, StoredSession};

pub(super) const WORKS: u8 = 0;
pub(super) const FAILS: u8 = 1;
/// Rows are stored, but no position of a worker.
const FAILS_POSITIONS: u8 = 2;
/// Rows are stored, but no Clear.
const FAILS_CLEARS: u8 = 3;

/// Its default account is not retired, as those of the large providers are.
pub(super) const PROVIDER: &str = "matrix-pi-openai";
pub(super) const MOVED: &str = "moved";
pub(super) const OTHER: &str = "other";

struct Failing(Ledger, Arc<AtomicU8>);

impl Record for Failing {
    fn load(&self, session_id: String) -> Answer<Option<StoredSession>> {
        self.0.load(session_id)
    }

    fn commit(&self, commit: Arc<Commit>) -> Answer<usize> {
        let positions = commit.sessions.iter().any(|one| !one.positions.is_empty());
        let clears = commit
            .sessions
            .iter()
            .any(|one| one.cleared_before.is_some());
        match self.1.load(Ordering::SeqCst) {
            FAILS => Box::pin(async { anyhow::bail!("the disk is full") }),
            FAILS_POSITIONS if positions => Box::pin(async { anyhow::bail!("not this one") }),
            FAILS_CLEARS if clears => Box::pin(async { anyhow::bail!("not the Clear") }),
            _ => self.0.commit(commit),
        }
    }
}

pub(super) async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    // The longest wait is for a loss to be told: up to 40 s until the next
    // request is due, and then 70 s until the one after it, which both go out
    // with a heartbeat.
    for _ in 0..7_000 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

/// The texts of one kind in the stored transcript of `moved`.
pub(super) async fn texts(store: &crate::store::Store, kind: &str) -> Vec<String> {
    let (mut texts, mut before) = (Vec::new(), u64::MAX);
    loop {
        let page = store.history_page(MOVED, before, 200).await.unwrap();
        for row in page.0.iter().rev() {
            if let Event::Update { update } = &row.event
                && update["sessionUpdate"] == kind
                && let Some(text) = update["content"]["text"].as_str()
            {
                texts.push(text.to_owned());
            }
        }
        match page.0.first() {
            Some(first) if first.seq < before && !page.2 => before = first.seq,
            _ => break,
        }
    }
    texts.reverse();
    texts
}

pub(super) struct Scene {
    pub(super) directory: tempfile::TempDir,
    pub(super) machine: Machine,
    gate: Gate,
    mode: Arc<AtomicU8>,
    pub(super) home: TranscriptHome,
    pub(super) controller: HubController,
}

impl Scene {
    /// Both sessions had one turn, and then one of them moved while no
    /// Controller ran.
    pub(super) async fn new() -> Self {
        Self::with(true).await
    }

    /// With a Controller that has the ledger, and `moved` in it or not yet.
    pub(super) async fn with(moved: bool) -> Self {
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
        if moved {
            home.take(&store, MOVED, &[("worker-0", taken)]).await;
        }
        drop(store);
        let mode = Arc::new(AtomicU8::new(WORKS));
        let mut gate = Gate::default();
        gate.transcripts = Some(Transcripts {
            home: home.path(),
            ledger: home.ledger.clone(),
            record: Arc::new(Failing(home.ledger.clone(), mode.clone())),
        });
        let controller = HubController::start_held(directory.path(), &machine, None, &gate).await;
        assert_eq!(controller.hub().output_is_in_ledger(MOVED), moved);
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

    pub(super) fn mode(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    pub(super) async fn crash(self) -> Self {
        self.controller.end(End::Crash).await;
        let path = self.directory.path();
        let controller = HubController::start_held(path, &self.machine, None, &self.gate).await;
        Self { controller, ..self }
    }

    /// Stop, and give the moved session so many old rows of so many bytes.
    pub(super) async fn filled(self, rows: i64, bytes: i64) -> Self {
        self.controller.end(End::Release).await;
        let path = self.directory.path();
        crate::store::fixtures::fill_transcript(&path.join("matrix.sqlite"), MOVED, rows, bytes);
        let controller = HubController::start_held(path, &self.machine, None, &self.gate).await;
        Self { controller, ..self }
    }

    pub(super) async fn taken(&self, session: &str) {
        let taken = async || self.machine.unread(session) == 0;
        for _ in 0..6_000 {
            if taken().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (left, why) = (self.machine.unread(session), self.controller.explain());
        panic!("{left} events are not acknowledged: {}", why.await);
    }

    /// How often `text` is in the stored transcript.
    pub(super) async fn stored(&self, session: &str, text: &str) -> usize {
        let store = self.controller.store();
        let tail = store.load_restore_tail(session, 1_000).await.unwrap();
        let has = |event: &Event| matches!(event, Event::Update { update } if update["content"]["text"] == text);
        tail.events.iter().filter(|row| has(&row.event)).count()
    }

    /// The texts of the agent, in the order in which the transcript has them.
    pub(super) async fn messages(&self) -> Vec<String> {
        self.texts("agent_message_chunk").await
    }

    /// How often the transcript has `text` as a message of the owner.
    pub(super) async fn said(&self, text: &str) -> usize {
        let said = self.texts("user_message_chunk").await;
        said.iter().filter(|one| *one == text).count()
    }

    async fn texts(&self, kind: &str) -> Vec<String> {
        texts(&self.controller.store(), kind).await
    }

    /// How often the stored transcript says that output was lost.
    async fn lost_lines(&self) -> usize {
        let store = self.controller.store();
        let tail = store.load_restore_tail(MOVED, 1_000).await.unwrap();
        let told = |event: &Event| {
            matches!(event, Event::Lifecycle { detail, .. }
                if detail.as_deref() == Some(OUTPUT_LOST))
        };
        tail.events.iter().filter(|row| told(&row.event)).count()
    }

    /// The main Store has the mark of a pause, or has it no longer.
    async fn marked(&self, expected: bool) {
        // The setting is on its way there.
        tokio::time::sleep(Duration::from_millis(500)).await;
        until("the mark is as expected", async || {
            self.is_marked().await == expected
        })
        .await;
    }

    async fn is_marked(&self) -> bool {
        let settings = self.controller.store().load_settings().await.unwrap();
        let key = format!("session_output_pause:{MOVED}");
        settings
            .iter()
            .any(|(name, mark)| *name == key && !mark.is_null())
    }

    /// Why the moved session does nothing.
    fn reason(&self) -> Option<String> {
        let info = self.controller.hub().session_info(MOVED);
        info.unwrap().meta.history_unavailable
    }

    /// Whether the app is told that rows of the queue still have to be stored.
    fn saving(&self, session: &str) -> bool {
        let patch = self.controller.hub().queue_resync(session);
        matches!(patch, Some(Outbound::SyncPatch { value, .. })
            if value.get("saving").is_some())
    }

    pub(super) fn queued(&self, session: &str) -> usize {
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
/// it keeps the prompt as a draft too, as after any lost connection, until the
/// worker shows the prompt.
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
    let seen = scene.controller.seen(session, "from the owner");
    assert_eq!(seen, (0, 0, 1), "{state}");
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

fn say_many(machine: &Machine, texts: std::ops::Range<usize>) {
    for n in texts {
        machine.say(MOVED, &format!("id-{n}"), &format!("m{n}"));
    }
}

fn many(texts: std::ops::Range<usize>) -> Vec<String> {
    texts.map(|n| format!("m{n}")).collect()
}

/// An outage in which the worker writes more than the Controller keeps, and
/// ends its turn while a prompt waits.
async fn an_outage(scene: &Scene) {
    let (machine, controller) = (&scene.machine, &scene.controller);
    controller.submit(MOVED, "second", "second").await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    machine.echo(MOVED, "second", "second");
    controller.submit(MOVED, "third", "third").await;
    scene.taken(MOVED).await;
    assert_eq!(scene.queued(MOVED), 1);

    scene.mode(FAILS);
    say_many(machine, 0..1_500);
    until("it is paused", async || scene.reason().is_some()).await;
    let cancel = crate::acp::AgentCommand::Cancel;
    controller.state().supervisor.send(MOVED, cancel).unwrap();
    until("a cancel still arrives", async || {
        machine
            .commands()
            .iter()
            .any(|one| one.contains(MOVED) && one.starts_with("cancel"))
    })
    .await;
    machine.finish(MOVED);
    machine.say(OTHER, "b", "from the other one");
    scene.taken(OTHER).await;
    assert_eq!(scene.reason().as_deref(), Some(NOT_STORED));
    assert!(!controller.hub().output_is_held(MOVED));
    assert_eq!(machine.unread(MOVED), 1_502, "nothing is acknowledged");
    assert_eq!(machine.settled().await.len(), 3, "the queue waits");
    assert_eq!(machine.replays(), [""; 0], "it could not be stored yet");
}

#[tokio::test]
async fn an_outage_longer_than_the_limits_ends_by_itself() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    let connections = machine.connections();
    an_outage(&scene).await;
    scene.mode(WORKS);
    assert!(machine.wait_for(4).await, "{}", controller.explain().await);
    scene.taken(MOVED).await;
    assert_eq!(scene.messages().await, many(0..1_500));
    let delivered = machine.settled().await;
    let ids: Vec<_> = delivered.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, [MOVED, OTHER, "second", "third"], "each one once");
    assert_eq!(machine.overlapping(), 0);
    assert_eq!(machine.launches(), 2, "no worker starts anew");
    assert_eq!(machine.connections(), connections, "no session reconnects");
    assert!(machine.replays().iter().all(|session| session == MOVED));
    assert_eq!(scene.reason(), None);
    assert_eq!((scene.queued(MOVED), controller.drafts(MOVED)), (0, 0));
}

#[tokio::test]
async fn an_older_machine_sends_the_missed_output_when_it_connects() {
    let mut scene = Scene::new().await;
    let machine = scene.machine.clone();
    let connections = machine.connections();
    machine.drop_replays(usize::MAX);
    an_outage(&scene).await;
    scene.mode(WORKS);
    until("it is asked", async || !machine.replays().is_empty()).await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(scene.reason().as_deref(), Some(NOT_REPEATED));
    assert_eq!(machine.replays().len(), 1, "not again at once");
    assert_eq!(machine.connections(), connections, "nothing is forced");
    assert!(!scene.controller.hub().output_is_held(MOVED));
    assert_eq!(machine.settled().await.len(), 3, "the queue waits");

    scene.controller.reconnect(&machine).await;
    let why = scene.controller.explain();
    assert!(machine.wait_for(4).await, "{}", why.await);
    scene.taken(MOVED).await;
    assert_eq!(scene.messages().await, many(0..1_500));
    assert_eq!(machine.settled().await.len(), 4);
    assert_eq!(scene.reason(), None);
}

/// The turn and the agent end during the outage. The worker stays for its
/// events, so nothing is lost.
#[tokio::test]
async fn the_output_of_an_agent_that_ended_in_an_outage_is_requested() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    let connections = machine.connections();
    an_outage(&scene).await;
    machine.end_agent(MOVED);
    until("the Controller hears of it", async || {
        controller.hub().status(MOVED) == Some(Status::Exited)
    })
    .await;
    assert_eq!(scene.reason().as_deref(), Some(NOT_STORED));
    scene.mode(WORKS);
    scene.taken(MOVED).await;
    until("the pause is over", async || scene.reason().is_none()).await;
    assert_eq!(scene.messages().await, many(0..1_500));
    assert_eq!(scene.lost_lines().await, 0);
    assert!(!machine.replays().is_empty());
    assert_eq!(machine.connections(), connections, "nothing is forced");
    // An agent that ended is started by a person only, as in every session.
    assert_eq!(machine.settled().await.len(), 3, "nothing by itself");
    assert_eq!(scene.queued(MOVED), 1);
}

/// The Machine answers the request with what it knows about the session.
#[tokio::test]
async fn output_lost_with_its_worker_is_told_without_a_new_connection() {
    let scene = Scene::new().await;
    let machine = &scene.machine;
    let connections = machine.connections();
    an_outage(&scene).await;
    machine.lose_worker(MOVED);
    scene.mode(WORKS);
    until("the pause is over", async || scene.reason().is_none()).await;
    until("it is told", async || scene.lost_lines().await == 1).await;
    assert_eq!(machine.connections(), connections, "nothing is forced");
    assert_eq!(machine.settled().await.len(), 3, "nothing by itself");
    assert_eq!(machine.launches(), 2, "no worker starts");
    assert_eq!(scene.queued(MOVED), 1);
}

/// The Controller restarts during the pause, and the worker is gone too. Only the
/// mark knows that output is missing.
#[tokio::test]
async fn output_lost_during_a_restart_is_told_once() {
    let mut scene = Scene::new().await;
    let machine = scene.machine.clone();
    an_outage(&scene).await;
    machine.lose_worker(MOVED);
    scene = scene.crash().await;
    assert_eq!(scene.reason().as_deref(), Some(NOT_REPEATED));
    // The ledger fails still, and the Controller stops before it can say more.
    tokio::time::sleep(Duration::from_secs(1)).await;
    scene = scene.crash().await;
    scene.mode(WORKS);
    until("the pause is over", async || scene.reason().is_none()).await;
    assert_eq!(scene.lost_lines().await, 1);
    // The line is stored, so the mark goes.
    scene.marked(false).await;
    assert_eq!(machine.settled().await.len(), 3, "nothing by itself");
    assert_eq!(machine.launches(), 2, "no worker starts");
    assert_eq!(scene.queued(MOVED), 1);
    let (_, drafts, _) = scene.controller.seen(MOVED, "second");
    let said = scene.said("second").await;
    assert!(drafts + said > 0, "the owner sees what was sent");

    scene = scene.crash().await;
    tokio::time::sleep(Duration::from_secs(25)).await;
    assert_eq!((scene.reason(), scene.lost_lines().await), (None, 1));
    assert_eq!(machine.settled().await.len(), 3);
}

/// The worker outlives the restart, so nothing is lost and nothing is told.
#[tokio::test]
async fn a_pause_goes_on_after_a_restart_and_ends_with_the_output() {
    let mut scene = Scene::new().await;
    let machine = scene.machine.clone();
    an_outage(&scene).await;
    scene.marked(true).await;
    scene = scene.crash().await;
    scene.mode(WORKS);
    scene.taken(MOVED).await;
    until("the pause is over", async || scene.reason().is_none()).await;
    assert_eq!(scene.messages().await, many(0..1_500));
    assert_eq!(scene.lost_lines().await, 0);
    scene.marked(false).await;
    let why = scene.controller.explain();
    assert!(machine.wait_for(4).await, "{}", why.await);
    let delivered = machine.settled().await;
    let ids: Vec<_> = delivered.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, [MOVED, OTHER, "second", "third"], "each one once");
    assert_eq!(machine.launches(), 2, "no worker starts anew");
}

/// The ledger cannot be read when the Controller starts again during the pause.
/// Its session has no history, and nothing is known of what the ledger has.
async fn a_pause_without_history(worker_lives: bool) {
    let mut scene = Scene::new().await;
    let machine = scene.machine.clone();
    an_outage(&scene).await;
    if !worker_lives {
        machine.lose_worker(MOVED);
    }
    let reader = tempfile::tempdir().unwrap();
    let link = |name: &str| {
        std::os::unix::fs::symlink(scene.home.path().join(name), reader.path().join(name)).unwrap();
    };
    link("objects");
    let ledger = reader.path().join("home.sqlite3");
    std::fs::write(&ledger, b"damaged".repeat(1_000)).unwrap();
    scene.gate.transcripts.as_mut().unwrap().home = reader.path().to_owned();
    scene.mode(WORKS);
    let commands = machine.commands().len();
    scene = scene.crash().await;
    let hub = scene.controller.hub();
    assert!(hub.session_is_cold(MOVED));
    assert!(hub.output_is_paused(MOVED));
    // Longer than an attempt to read the history and a request take.
    tokio::time::sleep(Duration::from_secs(25)).await;
    assert!(hub.session_is_cold(MOVED), "still without its history");
    assert!(hub.output_is_paused(MOVED));
    assert!(!hub.output_is_held(MOVED));
    assert!(scene.reason().is_some());
    scene.marked(true).await;
    assert_eq!(machine.settled().await.len(), 3, "nothing leaves");
    let sent = machine.commands();
    assert!(
        !sent[commands..].iter().any(|one| one.contains(MOVED)),
        "{sent:?}"
    );
    if worker_lives {
        assert_eq!(machine.unread(MOVED), 1_502, "nothing is acknowledged");
    }

    let connections = machine.connections();
    std::fs::remove_file(&ledger).unwrap();
    std::os::unix::fs::symlink(scene.home.path().join("home.sqlite3"), &ledger).unwrap();
    until("the pause is over", async || scene.reason().is_none()).await;
    assert!(!hub.session_is_cold(MOVED));
    scene.marked(false).await;
    assert_eq!(machine.launches(), 2, "no worker starts");
    assert_eq!(machine.connections(), connections, "no session reconnects");
    if worker_lives {
        scene.taken(MOVED).await;
        assert_eq!(scene.messages().await, many(0..1_500));
        assert_eq!(scene.lost_lines().await, 0);
        let why = scene.controller.explain();
        assert!(machine.wait_for(4).await, "{}", why.await);
        let delivered = machine.settled().await;
        let ids: Vec<_> = delivered.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, [MOVED, OTHER, "second", "third"], "each one once");
    } else {
        tokio::time::sleep(Duration::from_secs(12)).await;
        assert_eq!(scene.lost_lines().await, 1);
        assert_eq!(machine.settled().await.len(), 3, "nothing by itself");
        assert_eq!(scene.queued(MOVED), 1);
    }
}

#[tokio::test]
async fn a_pause_waits_for_the_history_and_ends_with_the_output() {
    a_pause_without_history(true).await;
}

#[tokio::test]
async fn a_pause_waits_for_the_history_and_then_tells_the_loss() {
    a_pause_without_history(false).await;
}

/// A pause may last. Whatever stops idle workers by itself passes the session by
/// without trying, and a person who asks is told why. The other session is
/// treated as before.
#[tokio::test]
async fn nothing_stops_the_worker_of_a_paused_session_or_keeps_trying() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    let (hub, supervisor) = (controller.hub(), &controller.state().supervisor);
    scene.mode(FAILS);
    say_many(machine, 0..1_500);
    until("it is paused", async || scene.reason().is_some()).await;

    let device = hub.session_machine_id(MOVED).unwrap();
    let candidates = session_reclaim::candidates(controller.state(), &device);
    assert_eq!(candidates.len(), 2);
    let alone = |id: &str| {
        let mut candidates = candidates.clone();
        candidates.retain(|one| one.id == id);
        session_reclaim::choose(&candidates, Duration::ZERO).is_some()
    };
    assert!(!alone(MOVED), "no memory or slot is reclaimed from it");
    assert!(alone(OTHER));

    let offer = crate::model::ProviderUpdateOffer {
        version: "99.0.0".into(),
        digest: "newer".into(),
        when_idle: true,
        automatic_after: None,
        on_open: false,
    };
    for (session, updates) in [(MOVED, false), (OTHER, true)] {
        hub.publish_provider_update_offers([(session.to_owned(), offer.clone())].into());
        assert_eq!(hub.provider_update_poll_ready(), updates, "{session}");
        let meta = hub.session_info(session).unwrap().meta;
        let newer = crate::supervisor::ProviderGeneration {
            account_id: None,
            version: "99.0.0",
            digest: "newer",
            auth_generation: None,
            behavior: None,
        };
        let refused = supervisor.reload_session_provider(&meta, newer, true, None);
        let refused = refused.unwrap_err();
        assert_eq!(
            refused.contains("could not be stored"),
            !updates,
            "{refused}"
        );
    }
    hub.publish_provider_update_offers(Default::default());
    let refused = supervisor.hibernate_session(MOVED).unwrap_err();
    assert!(refused.contains("could not be stored"), "{refused}");
    supervisor.hibernate_session(OTHER).unwrap();
    until("the other one is asked to sleep", async || {
        let asked = machine.commands();
        asked.iter().any(|one| one.starts_with("hibernate"))
    })
    .await;
    let asked = machine.commands();
    let mut asked = asked.iter().filter(|one| one.starts_with("hibernate"));
    assert!(asked.all(|one| one.contains(OTHER)));
    assert_eq!(machine.launches(), 2);

    scene.mode(WORKS);
    until("the pause is over", async || scene.reason().is_none()).await;
    assert_eq!(scene.messages().await, many(0..1_500));
    supervisor.hibernate_session(MOVED).unwrap();
}

/// The worker dies during the outage, with the end of its turn. Whether that
/// prompt was carried out is not known any more. This Machine does not answer.
#[tokio::test]
async fn output_lost_with_its_worker_is_told_once_and_the_queue_waits() {
    let mut scene = Scene::new().await;
    let machine = scene.machine.clone();
    machine.drop_replays(usize::MAX);
    an_outage(&scene).await;
    machine.lose_worker(MOVED);
    scene.mode(WORKS);
    until("it is asked", async || !machine.replays().is_empty()).await;
    // The Machine reports a worker that ended and one that also lost its
    // process in the same way until the next connection.
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert_eq!(scene.reason().as_deref(), Some(NOT_REPEATED));
    assert_eq!(scene.lost_lines().await, 0);

    scene.controller.reconnect(&machine).await;
    until("the pause is over", async || scene.reason().is_none()).await;
    let controller = &scene.controller;
    until("it is told", async || scene.lost_lines().await == 1).await;
    let stored = scene.messages().await;
    assert_eq!(stored, many(0..stored.len()), "what was taken stays");
    assert_eq!(machine.settled().await.len(), 3, "nothing by itself");
    assert_eq!(machine.launches(), 2, "no worker starts");
    assert_eq!(scene.queued(MOVED), 1);
    assert_eq!(
        scene.said("second").await,
        1,
        "the owner sees what was sent"
    );

    let person = &RequestCaller::Person;
    controller.hub().drain_now(MOVED, person);
    assert!(machine.wait_for(4).await, "{}", controller.explain().await);
    let delivered = machine.settled().await;
    let ids: Vec<_> = delivered.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, [MOVED, OTHER, "second", "third"], "each one once");
    assert_eq!(scene.lost_lines().await, 1);
}

/// What becomes of output that the Machine kept over a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kept {
    Arrives,
    /// The worker is lost after the Machine sent it. The connection keeps the
    /// order, so the Controller still takes it before it hears of the loss.
    OnItsWay,
    /// The worker is lost before the Machine sent any of it.
    Lost,
}

/// The Controller restarts during the pause. The Machine has the echo of a prompt
/// whose agent ended, so nobody may take that prompt for lost before the output is
/// here, or the worker is gone with it. Afterwards the prompt is in the transcript
/// or it is a draft, and never both.
async fn a_prompt_with_its_echo_at_the_machine(kept: Kept) {
    let mut scene = Scene::new().await;
    let machine = scene.machine.clone();
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(machine.wait_for(3).await);
    scene.taken(MOVED).await;
    scene.mode(FAILS);
    say_many(&machine, 0..1_100);
    until("it is paused", async || scene.reason().is_some()).await;
    // From here on the Machine sends no output, whatever is asked of it.
    machine.hold_events(true);
    machine.answer_commands(true);
    machine.drop_replays(usize::MAX);
    machine.echo(MOVED, "second", "second");
    // No worker with a turn is left that could still have the prompt.
    machine.finish(MOVED);
    machine.end_agent(MOVED);
    scene.marked(true).await;
    // What was taken is stored, so the rest fits at once later.
    scene.mode(WORKS);
    until("the backlog is stored", async || {
        machine.unread(MOVED) < 1_000
    })
    .await;
    scene = scene.crash().await;

    assert!(scene.controller.settle_handoffs(true).await, "too early");
    assert_eq!(scene.controller.drafts(MOVED), 0);
    assert!(scene.reason().is_some(), "a person sees why");
    assert_eq!(scene.said("second").await, 0, "{kept:?}: it is held");
    if kept != Kept::Lost {
        machine.send_held(MOVED);
    }
    if kept != Kept::Arrives {
        machine.lose_worker(MOVED);
    }
    machine.drop_replays(0);
    if kept == Kept::Lost {
        // The waits between requests begin anew, however long the start took.
        scene.controller.reconnect(&machine).await;
    }
    until("the pause is over", async || scene.reason().is_none()).await;
    assert!(!scene.controller.settle_handoffs(true).await);
    let (said, drafts) = if kept == Kept::Lost { (0, 1) } else { (1, 0) };
    assert_eq!(scene.said("second").await, said, "{kept:?}");
    assert_eq!(scene.controller.drafts(MOVED), drafts, "{kept:?}");
    assert_eq!(scene.lost_lines().await, drafts, "{kept:?}");
    assert_eq!(machine.settled().await.len(), 3, "nothing by itself");
}

#[tokio::test]
async fn a_prompt_whose_echo_the_machine_keeps_is_not_taken_for_lost() {
    a_prompt_with_its_echo_at_the_machine(Kept::Arrives).await;
}

#[tokio::test]
async fn a_prompt_whose_echo_the_machine_keeps_arrives_before_the_loss() {
    a_prompt_with_its_echo_at_the_machine(Kept::OnItsWay).await;
}

#[tokio::test]
async fn a_prompt_whose_echo_the_machine_keeps_is_a_draft_once_that_is_lost() {
    a_prompt_with_its_echo_at_the_machine(Kept::Lost).await;
}

/// The Machine leaves time between two replays of a session and drops a request
/// that comes too early. The Controller asks again by itself.
#[tokio::test]
async fn a_dropped_replay_request_is_repeated() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    let connections = machine.connections();
    machine.drop_replays(1);
    an_outage(&scene).await;
    scene.mode(WORKS);
    assert!(machine.wait_for(4).await, "{}", controller.explain().await);
    scene.taken(MOVED).await;
    assert!(machine.replays().len() >= 2, "{:?}", machine.replays());
    assert_eq!(scene.messages().await, many(0..1_500));
    assert_eq!(machine.settled().await.len(), 4, "each prompt once");
    assert_eq!(machine.connections(), connections, "nothing is forced");
    assert_eq!(scene.reason(), None);
}

#[tokio::test]
async fn a_burst_at_a_working_ledger_arrives_whole() {
    let scene = Scene::new().await;
    let hub = scene.controller.hub();
    say_many(&scene.machine, 0..5_000);
    scene.taken(MOVED).await;
    assert!(!hub.output_is_held(MOVED));
    assert_eq!(scene.messages().await, many(0..5_000));
}

/// Its queue row cannot be saved during an outage, so the event comes again.
#[tokio::test]
async fn a_prompt_returned_in_an_outage_is_sent_once_after_it() {
    let scene = Scene::new().await;
    let (machine, controller) = (&scene.machine, &scene.controller);
    let connections = machine.connections();
    machine.lose_prompts(true);
    controller.submit(MOVED, "owner", "from the owner").await;
    until("the prompt is on its way", async || {
        machine.lost_prompt().is_some()
    })
    .await;
    machine.lose_prompts(false);
    scene.mode(FAILS);
    machine.say(MOVED, "a", "m0");
    let command = machine.lost_prompt().unwrap();
    machine.return_prompt(MOVED, &command, "owner", "from the owner");
    until("it is paused", async || scene.reason().is_some()).await;
    machine.say(MOVED, "b", "m1");
    assert!(!controller.hub().output_is_held(MOVED));
    assert_eq!(machine.settled().await.len(), 2);

    scene.mode(WORKS);
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    scene.taken(MOVED).await;
    assert_eq!(machine.settled().await.len(), 3, "once");
    assert_eq!(scene.messages().await, many(0..2));
    assert_eq!(machine.connections(), connections);
    assert_eq!((scene.queued(MOVED), controller.drafts(MOVED)), (0, 0));
}

pub(super) fn owner() -> ProductPrincipal {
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

impl Scene {
    /// Nothing of the cleared conversation, for a reader or in the Hub.
    async fn shows_no(&self, texts: &[&str]) {
        for text in texts {
            assert_eq!(self.stored(MOVED, text).await, 0, "{text}");
            if let Some((log, _)) = self.controller.hub().snapshot(MOVED) {
                let shown = format!("{log:?}");
                assert!(!shown.contains(text), "{text}: {shown}");
            }
        }
    }

    /// While a Clear is not finished, nothing copies or ends the session.
    async fn refuses_copies(&self) {
        let (state, hub) = (self.controller.state(), self.controller.hub());
        assert!(hub.clear_pending(MOVED));
        assert!(hub.pin_and_freeze_source(MOVED, None).is_err(), "no fork");
        let moved = [MOVED.to_owned()];
        let trashed = session_trash::trash(state, &owner(), &[], &moved).await;
        assert!(trashed.is_err());
        assert!(!hub.session_is_trashed(MOVED));
        assert!(hub.begin_clear_conversation(MOVED).is_err());
    }
}

/// The main Store has committed the Clear, and the ledger refuses it. The old
/// worker still says something, and the owner already writes on. The Controller
/// stops `crashes` times before the ledger works again.
async fn a_clear_that_the_ledger_delays(crashes: usize) {
    let mut scene = Scene::new().await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    scene.machine.say(MOVED, "a", "an old answer");
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    assert_eq!(scene.stored(MOVED, "an old answer").await, 1);

    scene.mode(FAILS_CLEARS);
    let command =
        client_commands::reset_session_command(scene.controller.state(), MOVED.to_owned());
    assert!(command.is_break());
    until("the main Store has cleared it", async || {
        let store = scene.controller.store();
        store.pending_clear(MOVED).await.unwrap().is_some()
    })
    .await;
    scene.machine.say(MOVED, "b", "a late answer");
    scene.controller.submit(MOVED, "next", "next").await;
    let old = ["an old answer", "a late answer"];
    for crash in 0..=crashes {
        if crash > 0 {
            // The prompt waits for the ledger like the rows before it, so the
            // crash loses it. The prompt API has not confirmed it, and its
            // caller sends it once more.
            let hub = scene.controller.hub();
            let saved = hub.pending_saved(MOVED, Duration::from_millis(200));
            assert!(!saved.await);
            scene = scene.crash().await;
            scene.controller.submit(MOVED, "next", "next").await;
        }
        scene.refuses_copies().await;
        // Time for whatever would go out by itself.
        assert_eq!(scene.machine.settled().await.len(), 3);
        assert_eq!(scene.queued(MOVED), 0, "not stored, so not shown as queued");
        assert!(scene.saving(MOVED));
        assert_eq!(scene.stored(MOVED, old[0]).await, 0);
        assert_eq!(scene.stored(MOVED, old[1]).await, 0);
        if crash > 0 {
            scene.shows_no(&old).await;
        }
    }
    // The other session goes on.
    scene.controller.submit(OTHER, "beside", "beside").await;
    assert!(scene.machine.wait_for(4).await);

    scene.mode(WORKS);
    let hub = scene.controller.hub();
    until("the Clear ends", async || !hub.clear_pending(MOVED)).await;
    // What the owner wrote for the new conversation goes out, and only once.
    assert!(
        scene.machine.wait_for(5).await,
        "{}",
        scene.controller.explain().await
    );
    let sent = scene.machine.settled().await;
    assert_eq!(sent.len(), 5, "{sent:?}");
    assert_eq!(sent[4].id, "next");
    scene.machine.say(MOVED, "c", "a new answer");
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    assert_eq!(scene.stored(MOVED, "a new answer").await, 1);
    scene.shows_no(&old).await;

    // A later start finds nothing to finish and nothing old.
    let ledger = |scene: &Scene| {
        let rows = "SELECT CAST(seq AS TEXT), coalesce(payload, object) \
                    FROM core_transcript_rows WHERE session_id = 'moved' ORDER BY seq";
        scene.home.pairs(rows)
    };
    let kept = ledger(&scene);
    assert!(!format!("{kept:?}").contains("old answer"));
    scene = scene.crash().await;
    let store = scene.controller.store();
    assert_eq!(store.pending_clear(MOVED).await.unwrap(), None);
    assert!(!scene.controller.hub().clear_pending(MOVED));
    assert!(!scene.controller.hub().output_is_held(MOVED));
    assert_eq!(scene.machine.settled().await.len(), 5);
    scene.shows_no(&old).await;
    assert_eq!(scene.stored(MOVED, "a new answer").await, 1);
    let after = ledger(&scene);
    assert_eq!(after[..kept.len()], kept[..]);
}

#[tokio::test]
async fn a_clear_waits_for_the_ledger_and_shows_nothing_old() {
    a_clear_that_the_ledger_delays(0).await;
}

#[tokio::test]
async fn a_clear_goes_on_after_restarts() {
    a_clear_that_the_ledger_delays(2).await;
}

/// A message written during a pending Clear is not stored yet, and a crash then
/// loses it. The app was never told that it had arrived, so it still has the
/// text and sends it once more, and the worker gets it once.
#[tokio::test]
async fn a_crash_during_a_pending_clear_neither_hides_nor_repeats_a_message() {
    let mut scene = Scene::new().await;
    scene.mode(FAILS_CLEARS);
    let command =
        client_commands::reset_session_command(scene.controller.state(), MOVED.to_owned());
    assert!(command.is_break());
    until("the main Store has cleared it", async || {
        let store = scene.controller.store();
        store.pending_clear(MOVED).await.unwrap().is_some()
    })
    .await;
    let mut live = scene.controller.hub().subscribe();
    scene.controller.submit(MOVED, "next", "next").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut confirmed = Vec::new();
    while let Ok(frame) = live.try_recv() {
        if let Outbound::SyncPatch { confirmed: ids, .. } = frame.outbound() {
            confirmed.extend(ids.clone());
        }
    }
    assert!(!confirmed.contains(&"next".to_owned()), "no receipt");
    assert!(
        scene.saving(MOVED),
        "so the app goes on to show \"sending\""
    );

    scene = scene.crash().await;
    assert_eq!(scene.queued(MOVED), 0);
    scene.mode(WORKS);
    let hub = scene.controller.hub();
    until("the Clear ends", async || !hub.clear_pending(MOVED)).await;
    let sent = scene.machine.settled().await;
    assert_eq!(sent.len(), 2, "nothing goes out by itself: {sent:?}");
    let Some(Outbound::SyncPatch { confirmed, .. }) = hub.queue_resync(MOVED) else {
        panic!("the session is there");
    };
    assert!(confirmed.is_empty(), "still no receipt: {confirmed:?}");

    // The app connects again, more than once.
    for _ in 0..3 {
        scene.controller.submit(MOVED, "next", "next").await;
    }
    assert!(
        scene.machine.wait_for(3).await,
        "{}",
        scene.controller.explain().await
    );
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    scene = scene.crash().await;
    scene.controller.submit(MOVED, "next", "next").await;
    let sent = scene.machine.settled().await;
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(sent[2].id, "next");
}

/// The Controller stops right after the Clear ended, before it has replaced the
/// worker. What that worker says then belongs to the cleared conversation.
#[tokio::test]
async fn a_worker_of_a_cleared_conversation_adds_nothing_after_a_restart() {
    let mut scene = Scene::new().await;
    scene.controller.submit(MOVED, "second", "second").await;
    assert!(scene.machine.wait_for(3).await);
    scene.machine.finish(MOVED);
    scene.taken(MOVED).await;
    // The Machine does not get to replace the worker.
    scene.mode(FAILS_CLEARS);
    let command =
        client_commands::reset_session_command(scene.controller.state(), MOVED.to_owned());
    assert!(command.is_break());
    until("the main Store has cleared it", async || {
        let store = scene.controller.store();
        store.pending_clear(MOVED).await.unwrap().is_some()
    })
    .await;
    scene.machine.say(MOVED, "a", "a late answer");
    scene = scene.crash().await;
    scene.mode(WORKS);
    let hub = scene.controller.hub();
    until("the Clear ends", async || !hub.clear_pending(MOVED)).await;
    let launches = scene.machine.launches();
    scene.machine.say(MOVED, "b", "a later answer");
    tokio::time::sleep(Duration::from_secs(1)).await;
    scene.controller.reconnect(&scene.machine).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    scene.shows_no(&["a late answer", "a later answer"]).await;
    assert_eq!(scene.machine.settled().await.len(), 3);
    assert_eq!(
        scene.machine.launches(),
        launches,
        "nothing starts by itself"
    );
    // The next prompt starts a conversation of its own.
    scene.controller.submit(MOVED, "next", "next").await;
    assert!(
        scene.machine.wait_for(4).await,
        "{}",
        scene.controller.explain().await
    );
    scene.machine.say(MOVED, "c", "a new answer");
    scene.taken(MOVED).await;
    assert_eq!(scene.stored(MOVED, "a new answer").await, 1);
    scene.shows_no(&["a late answer", "a later answer"]).await;
}
