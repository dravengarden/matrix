//! The lane inside the real store writer, with a ledger that can fail.

use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::json;
use tokio::sync::{mpsc, watch};

use super::*;
use crate::agent_model::Event;
use crate::core::{PersistenceHealth, StoreSink};
use crate::server::background_jobs::run_store_writer_with_lane;
use crate::store::fixtures::{SqliteWriteLatch, TranscriptHome, session};
use crate::transcript::writer::Output;

const WORKS: u8 = 0;
const FAILS: u8 = 1;
const HANGS: u8 = 2;

const NOTICE: &str = "call-notice:one";
const NOTICE_STATE: &str =
    "SELECT state || ' ' || coalesce(echo_seq, '') FROM managed_call_notices";

struct Ledgers {
    ledger: Ledger,
    mode: Arc<AtomicU8>,
}

impl Record for Ledgers {
    fn load(&self, session_id: String) -> Answer<Option<StoredSession>> {
        self.ledger.load(session_id)
    }

    fn commit(&self, commit: Arc<Commit>) -> Answer<usize> {
        match self.mode.load(Ordering::SeqCst) {
            FAILS => Box::pin(async { anyhow::bail!("the disk is full") }),
            HANGS => Box::pin(std::future::pending()),
            _ => self.ledger.commit(commit),
        }
    }
}

struct World {
    store: Store,
    home: TranscriptHome,
    mode: Arc<AtomicU8>,
    limits: Limits,
    sink: Option<StoreSink>,
    acks: StoreAckSink,
    reports: mpsc::UnboundedReceiver<Report>,
    writer: tokio::task::JoinHandle<()>,
    _shutdown: watch::Sender<bool>,
    dir: tempfile::TempDir,
}

/// How long whoever waits for the ledger waits here. A commit on a busy host takes
/// less.
const WAIT: Duration = Duration::from_secs(5);
/// Whoever waits has been refused by then.
const REFUSED_BY_NOW: Duration = Duration::from_millis(5_500);

fn quick() -> Limits {
    Limits {
        wait: WAIT,
        retry: (Duration::from_millis(20), Duration::from_millis(50)),
        ..Limits::default()
    }
}

/// `moved` and `other` have moved, `old` is in the main Store.
async fn world(limits: Limits) -> World {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("m.sqlite3").display()
    );
    let store = Store::connect(&url, dir.path().join("a")).await.unwrap();
    store.migrate().await.unwrap();
    let home = TranscriptHome::new(&store).await;
    for id in ["moved", "other", "old"] {
        store.insert_session(&session(id)).await.unwrap();
        let next = HashMap::from([(id.to_owned(), 1)]);
        store
            .upsert_event_batch(&[row(id, 0, "first")], &next)
            .await
            .unwrap();
    }
    for id in ["moved", "other"] {
        home.take(&store, id, &[("w", 0)]).await;
    }
    let mode = Arc::new(AtomicU8::new(WORKS));
    let running = Running::start(&store, &home, &mode, limits);
    World {
        store,
        home,
        mode,
        limits,
        sink: Some(running.sink),
        acks: running.acks,
        reports: running.reports,
        writer: running.writer,
        _shutdown: running.shutdown,
        dir,
    }
}

/// The queue of one process.
struct Running {
    sink: StoreSink,
    acks: StoreAckSink,
    reports: mpsc::UnboundedReceiver<Report>,
    writer: tokio::task::JoinHandle<()>,
    shutdown: watch::Sender<bool>,
}

impl Running {
    fn start(store: &Store, home: &TranscriptHome, mode: &Arc<AtomicU8>, limits: Limits) -> Self {
        let (sink, rx) = StoreSink::channel(4_096, Arc::new(PersistenceHealth::default()));
        let (tell, reports) = mpsc::unbounded_channel();
        let (shutdown, stopped) = watch::channel(false);
        let acks = StoreAckSink::default();
        let lane = LaneConfig {
            record: Arc::new(Ledgers {
                ledger: home.ledger.clone(),
                mode: mode.clone(),
            }),
            reports: tell,
            limits,
        };
        // A test can stop the writer at one place.
        let latch = SqliteWriteLatch::current();
        let writer = run_store_writer_with_lane(
            store.clone(),
            rx,
            Arc::new(PersistenceHealth::default()),
            stopped,
            Some(acks.clone()),
            Some(lane),
        );
        let writer = tokio::spawn(SqliteWriteLatch::scope_optional(latch, writer));
        Self {
            sink,
            acks,
            reports,
            writer,
            shutdown,
        }
    }
}

/// A complete row: a prompt never joins the one before it.
fn row(id: &str, seq: u64, text: &str) -> Envelope {
    let update = json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": text}});
    Envelope {
        session_id: id.to_owned(),
        seq,
        event: Event::Update { update },
        cmid: Some(format!("c{seq}")),
    }
}

fn title(id: &str, title: &str) -> StoreWrite {
    StoreWrite::UpdateTitle {
        session_id: id.to_owned(),
        title: title.to_owned(),
    }
}

impl World {
    fn sql(&self, batch: &str) {
        let file = self.dir.path().join("m.sqlite3");
        let db = crate::actor_ledger::Connection::open(file).unwrap();
        db.execute_batch(batch).unwrap();
    }

    /// For a lane that the test drives itself.
    fn config(&self) -> (LaneConfig, mpsc::UnboundedReceiver<Report>) {
        let (reports, told) = mpsc::unbounded_channel();
        let record = Arc::new(Ledgers {
            ledger: self.home.ledger.clone(),
            mode: self.mode.clone(),
        });
        let limits = Limits::default();
        let config = LaneConfig {
            record,
            reports,
            limits,
        };
        (config, told)
    }

    fn send(&self, write: StoreWrite) {
        assert!(self.sink.as_ref().unwrap().send(write));
    }

    fn row(&self, id: &str, seq: u64) {
        self.send(StoreWrite::AppendEvent(row(id, seq, "text")));
    }

    fn mark(&self, id: &str, mark: MovedMark) {
        let session_id = id.to_owned();
        self.send(StoreWrite::Moved { session_id, mark });
    }

    fn end(&self, id: &str, runtime_seq: u64) {
        let output = Some(Output {
            worker_epoch: "w".to_owned(),
            runtime_seq,
            skipped: None,
        });
        self.mark(id, MovedMark::End { output });
    }

    /// Whether everything before it, of one session or of all, is stored.
    async fn barrier(&self, id: Option<&str>) -> Result<bool, String> {
        let (ack_id, answer) = self.acks.allocate();
        self.send(StoreWrite::Barrier {
            session_id: id.map(str::to_owned),
            beside_ledger: false,
            ack_id: Some(ack_id),
        });
        let limit = Duration::from_secs(20);
        tokio::time::timeout(limit, answer).await.unwrap().unwrap()
    }

    /// Where the ledger ends, and the last worker event it has.
    async fn stored(&self, id: &str) -> (u64, u64) {
        let stored = self.home.ledger.load(id.to_owned()).await.unwrap();
        let stored = stored.unwrap();
        let durable = stored.positions.iter().map(|one| one.durable).max();
        (stored.next_seq, durable.unwrap_or(0))
    }

    async fn rows_of_old(&self) -> usize {
        let rows = "SELECT CAST(seq AS TEXT) FROM events WHERE session_id = 'old'";
        self.store.texts(rows).await.len()
    }

    async fn title_of(&self, id: &str) -> String {
        let query = format!("SELECT title FROM sessions WHERE id = '{id}'");
        self.store.texts(&query).await.remove(0)
    }

    async fn report(&mut self) -> Report {
        let limit = Duration::from_secs(20);
        let report = tokio::time::timeout(limit, self.reports.recv());
        report.await.unwrap().unwrap()
    }

    async fn held(&mut self) -> String {
        match self.report().await {
            Report::Held { session_id, .. } => session_id,
            other => panic!("{other:?}"),
        }
    }

    async fn stop(&mut self) {
        self.sink = None;
        let limit = Duration::from_secs(20);
        let writer = tokio::time::timeout(limit, &mut self.writer);
        writer.await.unwrap().unwrap();
    }

    /// The process ends where it is, and another one starts.
    async fn crash(&mut self) {
        self.writer.abort();
        let _ = (&mut self.writer).await;
        let next = Running::start(&self.store, &self.home, &self.mode, self.limits);
        self.sink = Some(next.sink);
        (self.acks, self.reports) = (next.acks, next.reports);
        (self.writer, self._shutdown) = (next.writer, next.shutdown);
    }

    /// Ask for a Clear. The answer comes when it is durable everywhere.
    fn clear(&self, id: &str) -> crate::core::StoreAckRx {
        let (ack_id, answer) = self.acks.allocate();
        self.send(StoreWrite::ClearEvents {
            session_id: id.to_owned(),
            calls_before_ms: 0,
            fence: None,
            ack_id: Some(ack_id),
            turn_lost: None,
            cleared_worker: None,
        });
        answer
    }

    async fn noted(&self) -> Option<u64> {
        self.store.pending_clear("moved").await.unwrap()
    }

    /// Until the main Store has committed the Clear of `moved`.
    async fn cleared_in_main(&self) {
        let noted = async {
            while self.noted().await.is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let limit = Duration::from_secs(20);
        tokio::time::timeout(limit, noted).await.unwrap();
    }

    /// Everything that the ledger has of `moved`.
    fn ledger_rows(&self) -> Vec<(String, String)> {
        let rows = "SELECT CAST(seq AS TEXT), coalesce(payload, object) FROM core_transcript_rows \
                    WHERE session_id = 'moved' ORDER BY seq";
        self.home.pairs(rows)
    }

    fn ledger_seqs(&self) -> Vec<String> {
        self.ledger_rows().into_iter().map(|row| row.0).collect()
    }

    /// What a reader gets.
    async fn shown(&self) -> Vec<u64> {
        let page = self.store.history_page("moved", u64::MAX, 100).await;
        page.unwrap().0.iter().map(|row| row.seq).collect()
    }
}

async fn soon(answer: crate::core::StoreAckRx) -> Result<bool, String> {
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, answer).await.unwrap().unwrap()
}

fn stored(id: &str, runtime_seq: u64) -> Report {
    Report::Stored {
        session_id: id.to_owned(),
        worker_epoch: "w".to_owned(),
        runtime_seq,
    }
}

#[tokio::test]
async fn a_worker_event_is_acknowledged_after_all_its_rows() {
    let mut world = world(Limits::default()).await;
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 1);
    // The event also writes to the main Store, between its rows.
    world.send(title("moved", "new"));
    world.row("moved", 2);
    world.end("moved", 1);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.stored("moved").await, (3, 1));
    assert_eq!(world.title_of("moved").await, "new");
    assert_eq!(world.report().await, stored("moved", 1));
    // The effects are in the main Store, too.
    let position = "SELECT CAST(next_seq AS TEXT) FROM sessions WHERE id = 'moved'";
    assert_eq!(world.store.texts(position).await, ["3"]);
}

/// The second half of an event whose return has to be saved in between.
#[tokio::test]
async fn an_event_with_a_save_of_its_own_is_finished_after_the_save() {
    let mut world = world(Limits::default()).await;
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 1);
    world.mark("moved", MovedMark::End { output: None });
    world.send(title("moved", "saved"));
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    // Here a crash repeats the event: its row and the save are durable, and
    // the ledger still waits for it.
    assert_eq!(world.stored("moved").await, (2, 0));
    assert_eq!(world.title_of("moved").await, "saved");
    assert!(world.reports.try_recv().is_err(), "nothing to acknowledge");

    world.mark("moved", MovedMark::Begin);
    world.end("moved", 1);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.stored("moved").await, (2, 1));
    assert_eq!(world.report().await, stored("moved", 1));
}

#[tokio::test]
async fn a_failing_ledger_holds_back_only_the_moved_session() {
    let mut world = world(quick()).await;
    world.mode.store(FAILS, Ordering::SeqCst);
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 1);
    world.end("moved", 1);
    world.send(title("moved", "after the row"));
    world.row("old", 1);
    // It concerns every session, and stands behind the row that fails.
    world.send(StoreWrite::UpdateSessionOrder {
        order: vec!["old".to_owned(), "moved".to_owned()],
    });
    world.row("old", 2);
    assert_eq!(world.barrier(Some("old")).await, Ok(true));
    assert_eq!(world.rows_of_old().await, 3);

    assert!(world.barrier(Some("moved")).await.is_err());
    assert_eq!(world.stored("moved").await, (1, 0));
    assert_ne!(world.title_of("moved").await, "after the row");
    assert!(world.reports.try_recv().is_err(), "nothing to acknowledge");

    // It goes on by itself, with the same rows.
    world.mode.store(WORKS, Ordering::SeqCst);
    assert_eq!(world.report().await, stored("moved", 1));
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.stored("moved").await, (2, 1));
    assert_eq!(world.title_of("moved").await, "after the row");
}

#[tokio::test]
async fn a_ledger_that_does_not_answer_holds_back_only_moved_sessions() {
    let mut world = world(quick()).await;
    world.mode.store(HANGS, Ordering::SeqCst);
    world.row("moved", 1);
    world.row("old", 1);
    assert_eq!(world.barrier(Some("old")).await, Ok(true));
    assert_eq!(world.rows_of_old().await, 2);
    // Whoever waits gets an answer, and the queue goes on meanwhile.
    let (refused, stored) = tokio::join!(world.barrier(None), async {
        world.row("old", 2);
        world.barrier(Some("old")).await
    });
    assert!(refused.is_err());
    assert_eq!(stored, Ok(true));
    world.stop().await;
}

#[tokio::test]
async fn sessions_over_their_limit_are_held_and_the_others_go_on() {
    let limits = Limits {
        session_items: 8,
        ..quick()
    };
    let world = world(limits).await;
    world.mode.store(HANGS, Ordering::SeqCst);
    // The first commit never ends, so the rows behind it pile up.
    for seq in 1..400 {
        world.row("moved", seq);
        world.row("other", seq);
        world.row("old", seq);
    }
    world.send(StoreWrite::UpdateSessionOrder {
        order: vec!["old".to_owned()],
    });
    assert_eq!(world.barrier(Some("old")).await, Ok(true));
    assert_eq!(world.rows_of_old().await, 400);
    // A held session refuses whoever waits, and still keeps its own state.
    assert!(world.barrier(Some("moved")).await.is_err());
    assert!(world.barrier(Some("other")).await.is_err());
}

#[tokio::test]
async fn a_worker_event_without_an_end_is_not_stored() {
    let mut world = world(quick()).await;
    // The projection panicked or was cancelled.
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 1);
    world.mark("moved", MovedMark::Abort);
    assert_eq!(world.held().await, "moved");
    // Even its mark was lost.
    world.mark("other", MovedMark::Begin);
    world.row("other", 1);
    assert!(world.barrier(Some("other")).await.is_err());
    assert_eq!(world.held().await, "other");

    // A late end changes nothing, and nothing goes on by itself.
    world.end("other", 1);
    world.row("other", 2);
    assert!(world.barrier(Some("other")).await.is_err());
    assert_eq!(world.stored("moved").await, (1, 0));
    assert_eq!(world.stored("other").await, (1, 0));
    // Titles and the like do not depend on the rows.
    world.send(title("moved", "kept"));
    world.row("old", 1);
    assert_eq!(world.barrier(None).await, Ok(true));
    assert_eq!(world.title_of("moved").await, "kept");

    // Read again from the ledger, the replay of the same event is taken.
    world.mark("moved", MovedMark::Resume);
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 1);
    world.end("moved", 1);
    assert_eq!(world.report().await, stored("moved", 1));
    assert_eq!(world.stored("moved").await, (2, 1));
}

#[tokio::test]
async fn a_shutdown_between_the_marks_stores_and_acknowledges_nothing() {
    let mut world = world(Limits::default()).await;
    world.row("other", 1);
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 1);
    world.stop().await;
    assert_eq!(world.stored("moved").await, (1, 0));
    assert_eq!(world.stored("other").await.0, 2, "complete rows are kept");
    while let Ok(report) = world.reports.try_recv() {
        assert!(matches!(report, Report::Held { .. }), "{report:?}");
    }
}

#[tokio::test]
async fn a_row_that_does_not_continue_the_ledger_holds_the_session() {
    let mut world = world(Limits::default()).await;
    world.row("moved", 5);
    assert_eq!(world.held().await, "moved");
    assert_eq!(world.stored("moved").await, (1, 0));
    world.row("other", 1);
    assert_eq!(world.barrier(Some("other")).await, Ok(true));
}

/// A dispatched notice of `moved`, which its worker returns.
async fn dispatched(world: &World) {
    let notice = format!(
        "INSERT INTO managed_call_notices(completion_id, call_id, parent_session_id, state, \
         dispatch_started_at_ms, created_at_ms, updated_at_ms) \
         VALUES ('{NOTICE}', 'one', 'moved', 'enqueued', 5, 1, 1)"
    );
    // Its call is not needed here.
    let db = crate::actor_ledger::Connection::open(world.dir.path().join("m.sqlite3")).unwrap();
    db.execute_batch(&format!("PRAGMA foreign_keys = OFF; {notice}"))
        .unwrap();
}

fn give_back(ack_id: u64) -> StoreWrite {
    let row = json!({"id": "q", "text": "notice", "cmid": NOTICE});
    StoreWrite::UpdatePending {
        session_id: "moved".to_owned(),
        queue: vec![serde_json::from_value(row).unwrap()],
        drafts: Vec::new(),
        settled_notices: Vec::new(),
        released_claims: vec![crate::store::NoticeClaimRelease {
            completion_id: NOTICE.to_owned(),
            expected_stamp: Some(5),
            expected_command_id: None,
            expected_worker_epoch: None,
            require_worker_epoch_match: false,
            receipt_key: "worker:w:2".to_owned(),
            reconcile_only: false,
        }],
        retired_dispatches: Vec::new(),
        require_claim_release: true,
        ack_id: Some(ack_id),
        consumed_wakeup: None,
        ticket: None,
    }
}

fn echo(seq: u64) -> StoreWrite {
    let mut echo = row("moved", seq, "notice");
    echo.cmid = Some(NOTICE.to_owned());
    StoreWrite::AppendEvent(echo)
}

/// The echo of a notice came just before the notice is given back, and the
/// ledger is slow. The claim is not released, so nothing sends it again.
#[tokio::test]
async fn a_notice_is_given_back_only_after_the_rows_before_it() {
    let mut world = world(Limits::default()).await;
    dispatched(&world).await;
    world.mode.store(FAILS, Ordering::SeqCst);
    world.send(echo(1));
    let (ack, answer) = world.acks.allocate();
    world.send(give_back(ack));
    // Refused, or decided once the echo is known. Never released before.
    let refused = tokio::time::timeout(Duration::from_secs(20), answer).await;
    assert!(refused.unwrap().unwrap().is_err());
    assert_eq!(world.store.texts(NOTICE_STATE).await, ["enqueued "]);
    world.mode.store(WORKS, Ordering::SeqCst);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    let (ack, answer) = world.acks.allocate();
    world.send(give_back(ack));
    assert_eq!(answer.await.unwrap(), Ok(false), "it had arrived");
    let state = world.store.texts(NOTICE_STATE).await;
    assert!(state[0].ends_with(" 1"), "{state:?}");
    world.stop().await;
}

/// The same inside the real writer: the ledger was read for the release and said
/// that there is no echo, and now the echo comes, before the release commits.
/// Its row waits, so what was read stays true until the claim is released.
/// Nothing but the store queue releases a claim.
#[tokio::test]
async fn an_echo_during_a_release_is_stored_after_it() {
    let mut world = world(Limits::default()).await;
    dispatched(&world).await;
    world.stop().await;
    let latch = SqliteWriteLatch::new("notice_delivery::update_pending_with_notice_ops");
    let start = async { Running::start(&world.store, &world.home, &world.mode, world.limits) };
    let next = latch.scope(start).await;
    world.sink = Some(next.sink);
    (world.acks, world.reports) = (next.acks, next.reports);
    (world.writer, world._shutdown) = (next.writer, next.shutdown);

    let (ack, answer) = world.acks.allocate();
    world.send(give_back(ack));
    let reached = tokio::time::timeout(Duration::from_secs(20), latch.reached());
    reached.await.expect("the release begins");
    world.send(echo(1));
    world.row("other", 1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(world.stored("moved").await.0, 1, "the echo waits");
    assert_eq!(world.store.texts(NOTICE_STATE).await, ["enqueued "]);
    latch.release();
    assert_eq!(soon(answer).await, Ok(true), "it had not arrived");
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.stored("moved").await.0, 2);
    // A second receipt of the same return finds the echo and releases nothing.
    let (ack, answer) = world.acks.allocate();
    world.send(give_back(ack));
    assert_eq!(soon(answer).await, Ok(false));
    world.stop().await;
}

/// The other half: an echo right behind the release, which fails at first. It
/// may not reach the ledger between the read for the release and its commit.
#[tokio::test]
async fn a_row_waits_for_the_release_before_it() {
    let world = world(Limits::default()).await;
    let moved = ["moved".to_owned()];
    let config = world.config().0;
    let mut lane = MovedLane::new(world.store.clone(), moved, config, None);
    assert!(lane.take(give_back(1)).is_some(), "to the queue at once");
    assert!(lane.take(echo(1)).is_none());
    let retrying = HashSet::from(["moved"]);
    for _ in 0..20 {
        assert!(lane.pump(&retrying).is_empty());
        assert!(lane.jobs.is_empty(), "nothing of it starts");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(world.stored("moved").await.0, 1);
    finish(&mut lane).await;
    assert_eq!(world.stored("moved").await.0, 2);
}

/// Until nothing waits, runs or is not durable.
async fn finish(lane: &mut MovedLane) {
    let finished = async {
        while lane.is_active() {
            lane.pump(&HashSet::new());
            // Nothing wakes a lane that is done, only its longest wait.
            if lane.is_active() {
                lane.changed().await;
            }
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, finished).await.unwrap();
}

/// Hold `moved` while the job in question runs, and read it again as soon as
/// the lane says so. Whether it said so before the job had ended.
///
/// The test runtime has one thread, so a job that was just started stands still
/// until the test waits for something.
async fn hold_during(
    lane: &mut MovedLane,
    reports: &mut mpsc::UnboundedReceiver<Report>,
    job: fn(&Job) -> bool,
) -> bool {
    let mark = |mark| StoreWrite::Moved {
        session_id: "moved".to_owned(),
        mark,
    };
    let limit = Duration::from_secs(20);
    let started = async {
        loop {
            lane.pump(&HashSet::new());
            if lane.running.values().any(job) {
                return;
            }
            lane.changed().await;
        }
    };
    tokio::time::timeout(limit, started).await.unwrap();
    assert!(lane.take(mark(MovedMark::Abort)).is_none());
    // Nobody may resume it yet. A try changes nothing.
    let early = reports.try_recv().is_ok();
    if !early {
        assert!(lane.take(mark(MovedMark::Resume)).is_none());
        assert!(!lane.sessions.contains_key("moved"));
        let told = async {
            while reports.try_recv().is_err() {
                lane.changed().await;
            }
        };
        tokio::time::timeout(limit, told).await.unwrap();
        assert!(!lane.running.values().any(job));
    }
    assert!(lane.take(mark(MovedMark::Resume)).is_none());
    assert!(lane.sessions.contains_key("moved"));
    early
}

#[tokio::test]
async fn an_old_preparation_does_not_meet_a_session_that_is_read_again() {
    let world = world(Limits::default()).await;
    let (config, mut reports) = world.config();
    let moved = ["moved".to_owned()];
    let mut lane = MovedLane::new(world.store.clone(), moved, config, None);
    let append = |seq| StoreWrite::AppendEvent(row("moved", seq, "text"));
    assert!(lane.take(append(1)).is_none());
    let accepts = |job: &Job| matches!(job, Job::Accept(_));
    let early = hold_during(&mut lane, &mut reports, accepts).await;
    assert_eq!(world.stored("moved").await.0, 1, "nothing was durable");
    assert!(lane.take(append(1)).is_none());
    assert!(lane.take(append(2)).is_none());
    finish(&mut lane).await;
    assert_eq!(world.stored("moved").await.0, 3, "no row is lost");
    assert!(reports.try_recv().is_err(), "it is not held again");
    assert!(!early, "told before the old job ended");
}

#[tokio::test]
async fn an_old_projection_does_not_run_beside_a_new_one() {
    let world = world(Limits::default()).await;
    let (config, mut reports) = world.config();
    let moved = ["moved".to_owned()];
    let mut lane = MovedLane::new(world.store.clone(), moved, config, None);
    let append = |seq| StoreWrite::AppendEvent(row("moved", seq, "text"));
    assert!(lane.take(append(1)).is_none());
    let applies = |job: &Job| matches!(job, Job::Apply(_));
    let early = hold_during(&mut lane, &mut reports, applies).await;
    assert!(lane.take(append(2)).is_none());
    lane.pump(&HashSet::new());
    let running = lane.running.values().filter(|job| applies(job)).count();
    assert_eq!(running, 1, "one projection at a time");
    finish(&mut lane).await;
    assert_eq!(world.stored("moved").await.0, 3);
    let position = "SELECT CAST(next_seq AS TEXT) FROM sessions WHERE id = 'moved'";
    assert_eq!(world.store.texts(position).await, ["3"]);
    assert!(reports.try_recv().is_err(), "it is not held again");
    assert!(!early, "told before the old job ended");
}

/// A deletion orders all sessions of the queue, so it needs its own place here:
/// behind the rows of its session, and nowhere for a held one, unless its owner
/// gives it up.
#[tokio::test]
async fn a_deletion_follows_the_rows_of_its_session() {
    let mut world = world(quick()).await;
    let deleted = "SELECT id FROM sessions WHERE deleted_at_ms IS NOT NULL ORDER BY id";
    world.mode.store(FAILS, Ordering::SeqCst);
    world.row("moved", 1);
    world.send(StoreWrite::DeleteSession("moved".to_owned()));
    world.send(StoreWrite::DeleteSession("old".to_owned()));
    // Longer than others wait: nobody hears of a refusal here.
    tokio::time::sleep(REFUSED_BY_NOW).await;
    assert_eq!(world.store.texts(deleted).await, ["old"]);
    world.mode.store(WORKS, Ordering::SeqCst);
    let gone = async {
        while world.store.texts(deleted).await != ["moved", "old"] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, gone).await.unwrap();
    assert_eq!(world.stored("moved").await.0, 2, "its row came first");

    world.row("other", 9);
    world.held().await;
    world.send(StoreWrite::DeleteSession("other".to_owned()));
    assert_eq!(world.barrier(None).await, Ok(true));
    assert_eq!(world.store.texts(deleted).await, ["moved", "old"]);
    world.send(StoreWrite::Moved {
        session_id: "other".to_owned(),
        mark: MovedMark::Abandon,
    });
    world.send(StoreWrite::DeleteSession("other".to_owned()));
    assert_eq!(world.barrier(None).await, Ok(true));
    assert_eq!(world.store.texts(deleted).await, ["moved", "old", "other"]);
    world.stop().await;
}

#[tokio::test]
async fn a_fork_waits_until_the_ledger_has_frozen_its_rows() {
    // Long enough that a busy host stores the row in time once the ledger works.
    let world = world(Limits {
        wait: Duration::from_secs(5),
        ..quick()
    })
    .await;
    let floor = || {
        let floor = "SELECT CAST(freeze_floor AS TEXT), '' FROM core_transcript_sessions \
                     WHERE session_id = 'moved'";
        world.home.pairs(floor).remove(0).0
    };
    let freeze = || {
        let (ack_id, answer) = world.acks.allocate();
        world.send(StoreWrite::FreezeLineagePrefix {
            session_id: "moved".to_owned(),
            before_seq: 2,
            ack_id: Some(ack_id),
        });
        soon(answer)
    };
    world.row("moved", 1);
    world.mode.store(FAILS, Ordering::SeqCst);
    assert!(freeze().await.is_err(), "no fork");
    assert_eq!(floor(), "0");
    world.mode.store(WORKS, Ordering::SeqCst);
    for _ in 0..2 {
        assert_eq!(freeze().await, Ok(true));
        assert_eq!(floor(), "2");
    }
}

/// The main Store has cleared the session, and the ledger cannot.
#[tokio::test]
async fn a_clear_is_answered_when_the_ledger_has_cleared_too() {
    let mut world = world(quick()).await;
    world.row("moved", 1);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.shown().await, [0, 1]);
    world.mode.store(FAILS, Ordering::SeqCst);
    let mut answer = world.clear("moved");
    // The old worker still says something, before and after the answer.
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 2);
    world.end("moved", 1);
    world.cleared_in_main().await;
    assert_eq!(world.shown().await, [] as [u64; 0], "nothing old is shown");
    world.row("old", 1);
    assert_eq!(world.barrier(Some("old")).await, Ok(true));
    // Longer than others wait. This one was done, so it is not refused.
    tokio::time::sleep(REFUSED_BY_NOW).await;
    assert!(answer.try_recv().is_err(), "no answer yet");
    assert_eq!(world.ledger_seqs(), ["0", "1"]);
    assert_eq!(world.noted().await, Some(2));

    world.mode.store(WORKS, Ordering::SeqCst);
    assert_eq!(soon(answer).await, Ok(true));
    assert_eq!(world.noted().await, None);
    assert_eq!(world.ledger_rows(), []);
    // Now the Hub forgets its copy.
    world.mark("moved", MovedMark::Begin);
    world.row("moved", 3);
    world.end("moved", 2);
    world.mark("moved", MovedMark::Cleared { applied: true });
    world.row("moved", 4);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.ledger_seqs(), ["4"], "only the new conversation");
    assert_eq!(world.shown().await, [4]);
    assert_eq!(
        world.stored("moved").await,
        (5, 2),
        "the worker need not repeat"
    );
    while let Ok(report) = world.reports.try_recv() {
        assert!(matches!(report, Report::Stored { .. }), "{report:?}");
    }
}

/// The process stops at every place between the two commits, more than once.
#[tokio::test]
async fn a_start_finishes_a_clear_that_the_main_store_noted() {
    let mut world = world(quick()).await;
    world.row("moved", 1);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    world.mode.store(FAILS, Ordering::SeqCst);
    drop(world.clear("moved"));
    world.cleared_in_main().await;
    for _ in 0..2 {
        world.crash().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(world.ledger_seqs(), ["0", "1"]);
        assert_eq!(world.shown().await, [] as [u64; 0]);
        assert_eq!(world.noted().await, Some(2));
        assert!(world.reports.try_recv().is_err());
    }
    world.mode.store(WORKS, Ordering::SeqCst);
    let cleared = Report::Cleared {
        session_id: "moved".to_owned(),
    };
    assert_eq!(world.report().await, cleared);
    assert_eq!(world.noted().await, None);
    assert_eq!(world.ledger_rows(), []);
    assert_eq!(world.stored("moved").await, (2, 0));

    // This time the ledger was done and the note had not gone.
    let note = "INSERT INTO settings(key, value, updated_at_ms) \
                VALUES ('transcript_ledger:clear:moved', '2', 1)";
    world.sql(note);
    world.crash().await;
    // Rows that come at once wait for it. Here nobody cleared a Hub.
    world.row("moved", 2);
    assert_eq!(world.report().await, cleared);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.noted().await, None);
    assert_eq!(world.ledger_seqs(), ["2"]);
    assert_eq!(world.shown().await, [2]);
    // Without a note a start clears nothing.
    world.crash().await;
    world.row("moved", 3);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.ledger_seqs(), ["2", "3"]);
    assert!(world.reports.try_recv().is_err());
}

#[tokio::test]
async fn a_clear_that_the_main_store_refused_changes_nothing() {
    let world = world(quick()).await;
    let db = crate::actor_ledger::Connection::open(world.dir.path().join("m.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stop BEFORE DELETE ON events \
         BEGIN SELECT RAISE(ABORT, 'no'); END",
    )
    .unwrap();
    world.row("moved", 1);
    assert!(soon(world.clear("moved")).await.is_err());
    // The Hub ends it without having cleared anything.
    world.mark("moved", MovedMark::Cleared { applied: false });
    world.row("moved", 2);
    assert_eq!(world.barrier(Some("moved")).await, Ok(true));
    assert_eq!(world.noted().await, None);
    assert_eq!(world.shown().await, [0, 1, 2]);
}

/// Then the Hub shows rows that are gone, or nobody knows what it shows.
#[tokio::test]
async fn a_clear_that_the_hub_did_not_follow_holds_the_session() {
    let mut world = world(quick()).await;
    assert_eq!(soon(world.clear("moved")).await, Ok(true));
    world.row("moved", 1);
    world.mark("moved", MovedMark::Cleared { applied: false });
    assert_eq!(world.held().await, "moved");
    assert_eq!(soon(world.clear("other")).await, Ok(true));
    world.row("other", 1);
    assert_eq!(world.held().await, "other", "no word of it");
    assert_eq!(world.stored("moved").await, (1, 0));
    assert_eq!(world.stored("other").await, (1, 0));
    world.row("old", 1);
    assert_eq!(world.barrier(Some("old")).await, Ok(true));
}

const NOTE_CLEAR: &str = "INSERT INTO settings(key, value, updated_at_ms) \
                          VALUES ('transcript_ledger:clear:moved', '1', 1)";

/// A Clear from before the start, held while its note is read or removed.
#[tokio::test]
async fn an_old_note_of_a_clear_does_not_meet_a_session_that_is_read_again() {
    let reads: fn(&Job) -> bool = |job| matches!(job, Job::Note(_));
    for forgets in [false, true] {
        let mut world = world(Limits::default()).await;
        // Its own lane would finish the Clear too, if it starts late enough.
        world.stop().await;
        world.sql(NOTE_CLEAR);
        let (config, mut reports) = world.config();
        let mut lane = MovedLane::start(&world.store, config, None).await.unwrap();
        if forgets {
            // The first job of this kind reads the note.
            let forget = async {
                let is = |one: &Waiting| matches!(one.item, Item::Forget(..));
                while !lane.sessions["moved"].waiting.front().is_some_and(is) {
                    lane.pump(&HashSet::new());
                    lane.changed().await;
                }
            };
            let limit = Duration::from_secs(20);
            tokio::time::timeout(limit, forget).await.unwrap();
        }
        let early = hold_during(&mut lane, &mut reports, reads).await;
        let next = StoreWrite::AppendEvent(row("moved", 1, "new"));
        assert!(lane.take(next).is_none());
        finish(&mut lane).await;
        assert_eq!(world.ledger_seqs(), ["1"], "cleared, then the new row");
        assert_eq!(world.noted().await, None);
        while let Ok(report) = reports.try_recv() {
            assert!(!matches!(report, Report::Held { .. }), "{report:?}");
        }
        assert!(!early, "told before the old job ended");
    }
}

/// Should an answer still come out of turn, nothing is dropped for it.
#[tokio::test]
async fn an_answer_about_a_clear_out_of_turn_holds_the_session() {
    let answers: [fn(&mut MovedLane); 2] = [
        |lane| lane.noted("moved", Ok(Some(1))),
        |lane| lane.forgotten("moved", Ok(())),
    ];
    for answer in answers {
        let world = world(Limits::default()).await;
        let (config, mut reports) = world.config();
        let moved = ["moved".to_owned()];
        let mut lane = MovedLane::new(world.store.clone(), moved, config, None);
        let next = StoreWrite::AppendEvent(row("moved", 1, "text"));
        assert!(lane.take(next).is_none());
        answer(&mut lane);
        assert!(matches!(reports.try_recv(), Ok(Report::Held { .. })));
        assert!(lane.held.contains_key("moved"));
    }
}
