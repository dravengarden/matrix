use super::wal_tests::{WATCHDOG, lifetime, pending_purge, wal_store};
use super::*;
use crate::core::settings_keys::PROVIDER_UPDATE_FAILURE_PREFIX;
use crate::server::stop_deadline::{SERVING, StopDeadline, TASKS};
use crate::store::TestPool;
use crate::store::fixtures::{ErrorCounters, PoolLane, SqliteWriteLatch, session};
use crate::store::native_conversation_purges::PURGE_CLAIM_LEASE_MS;

struct Fixture {
    owner: PersistenceLifetime,
    hub: Hub,
    sink: StoreSink,
    receiver: Option<StoreReceiver>,
    runtime: Arc<RuntimeHealth>,
    health: Arc<PersistenceHealth>,
}

impl Fixture {
    fn new(dir: &tempfile::TempDir) -> Self {
        Self::with_queue(dir, 8)
    }

    fn with_queue(dir: &tempfile::TempDir, places: usize) -> Self {
        let health = Arc::new(PersistenceHealth::default());
        let (sink, receiver) = StoreSink::channel(places, health.clone());
        let runtime = Arc::new(RuntimeHealth::default());
        runtime.set_dispatcher(true);
        runtime.set_scheduler(true);
        runtime.set_purge_sweeper(true);
        Self {
            owner: lifetime(dir),
            hub: Hub::with_store(Some(sink.clone())),
            sink,
            receiver: Some(receiver),
            runtime,
            health,
        }
    }

    async fn try_start(&mut self, store: &Store) -> anyhow::Result<()> {
        self.owner
            .start_writer(
                store.clone(),
                self.receiver.take().unwrap(),
                &self.hub,
                self.runtime.clone(),
                self.health.clone(),
            )
            .await
    }

    async fn start(&mut self, store: &Store) {
        self.try_start(store).await.unwrap();
        assert!(self.runtime.is_healthy(true));
    }

    fn work(&mut self, store: Store) -> WriterWork {
        WriterWork::new(
            store,
            self.receiver.take().unwrap(),
            &self.hub,
            self.runtime.clone(),
            self.health.clone(),
            self.owner.store_shutdown.clone(),
        )
    }

    fn queued_event(&self) {
        assert!(self.sink.send(StoreWrite::AppendEvent(Envelope {
            session_id: "sess-drain-fixture".into(),
            event: Event::Update {
                update: serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"wal"}}),
            },
            seq: 1,
            cmid: None,
        })));
    }
}

#[tokio::test]
async fn sqlite_persistence_failed_constructor_or_abandoned_handshake_cannot_start_writer() {
    for fail in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = wal_store(&dir).await;
        let mut f = Fixture::new(&dir);
        let ack = f.hub.store_barrier().unwrap();
        let work = f.work(store);
        let lock = f.owner.lock.clone().unwrap();
        let stop = f.owner.gc_stop.clone();
        let domain = if fail {
            Domain::construction_failure(lock, work, stop)
        } else {
            Domain::launch(lock, work, stop)
        }
        .unwrap();
        let witness = domain.reaped_witness();
        f.owner.domain = Some(domain);
        if fail {
            let error = f.owner.domain.as_mut().unwrap().start().await.unwrap_err();
            assert!(format!("{error:#}").contains("fixture runtime construction failure"));
        }
        drop(f.owner);
        tokio::time::timeout(WATCHDOG, witness).await.unwrap();
        assert!(ack.await.unwrap().is_err());
        assert!(!f.runtime.is_healthy(true));
        assert!(!f.health.is_healthy());
    }
}

#[tokio::test]
async fn sqlite_persistence_writer_abort_before_first_poll_fails_existing_acks() {
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    let mut f = Fixture::new(&dir);
    let ack = f.hub.store_barrier().unwrap();
    let work = f.work(store);
    let task = work.spawn(&tokio::runtime::Handle::current());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(ack.await.unwrap().is_err());
    assert!(!f.runtime.is_healthy(true));
    assert!(!f.health.is_healthy());
    assert!(f.hub.store_barrier().is_none());
}

#[tokio::test]
async fn sqlite_persistence_writer_deadline_signals_watch_closes_queue_and_reaps() {
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    store
        .insert_session(&session("sess-drain-fixture"))
        .await
        .unwrap();
    let mut f = Fixture::new(&dir);
    let latch = SqliteWriteLatch::new("sessions::upsert_event_batch");
    f.queued_event();
    let ack = f.hub.store_barrier().unwrap();
    latch.scope(f.start(&store)).await;
    tokio::time::timeout(WATCHDOG, latch.reached())
        .await
        .unwrap();
    let shutdown = f.owner.store_shutdown();

    let error = f.owner.finish(Ok(())).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("store writer drain deadline expired")
    );
    assert!(
        *shutdown.borrow(),
        "the writer watch must be signalled as well as the queue closed"
    );
    assert!(ack.await.unwrap().is_err());
    assert!(!f.health.is_healthy());
    assert!(!f.runtime.is_healthy(true));
    assert!(f.hub.store_barrier().is_none());
    tokio::time::timeout(WATCHDOG, latch.exited())
        .await
        .unwrap();
    assert!(
        store
            .load_restore_tail("sess-drain-fixture", 1)
            .await
            .unwrap()
            .events
            .is_empty()
    );
}

#[tokio::test]
async fn sqlite_persistence_writer_panic_records_failure_and_refuses_readiness() {
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    store
        .insert_session(&session("sess-drain-fixture"))
        .await
        .unwrap();
    let mut f = Fixture::new(&dir);
    let latch = SqliteWriteLatch::new("sessions::upsert_event_batch");
    latch.panic_on_release();
    f.queued_event();
    let ack = f.hub.store_barrier().unwrap();
    latch.scope(f.start(&store)).await;
    tokio::time::timeout(WATCHDOG, latch.reached())
        .await
        .unwrap();
    latch.release();
    assert!(
        tokio::time::timeout(WATCHDOG, ack)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    assert!(f.owner.check_writer_ready().is_err());
    assert!(!f.runtime.is_healthy(true));
    assert!(!f.health.is_healthy());
    assert!(f.owner.finish(Ok(())).await.is_err());
}

#[tokio::test]
async fn sqlite_persistence_stop_reaps_real_gc_and_claim_before_writer_drain() {
    for after_commit in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = wal_store(&dir).await;
        pending_purge(&store, "sess-gc-first").await;
        pending_purge(&store, "sess-gc-second").await;
        let mut f = Fixture::new(&dir);
        f.start(&store).await;
        let latch = SqliteWriteLatch::new(if after_commit {
            "native_conversation_purges::committed"
        } else {
            "native_conversation_purges::claim_sqlite"
        });
        let machines = Arc::new(crate::machine_control::MachineControl::new(
            crate::service_identity::ServiceIdentity::fixture(),
        ));
        let gc = NativeGc::new(store.clone(), f.hub.clone(), machines).released();
        latch
            .scope(async {
                f.owner
                    .domain
                    .as_ref()
                    .unwrap()
                    .spawn_gc(gc, Duration::ZERO)
                    .unwrap();
            })
            .await;
        tokio::time::timeout(WATCHDOG, latch.reached())
            .await
            .unwrap();
        f.owner.stop_native_gc().await.unwrap();
        tokio::time::timeout(WATCHDOG, latch.exited())
            .await
            .unwrap();
        assert!(
            f.runtime.is_healthy(true),
            "writer must stay live for dispatcher drain"
        );
        let due = store
            .list_due_native_conversation_purges(i64::MAX, 16)
            .await
            .unwrap();
        assert_eq!(due.len(), 2);
        assert_eq!(
            due.iter()
                .filter(|row| row.state == "purging" && row.attempts == 1)
                .count(),
            usize::from(after_commit)
        );
        assert_eq!(
            due.iter()
                .filter(|row| row.state == "pending" && row.attempts == 0)
                .count(),
            if after_commit { 1 } else { 2 }
        );
        f.owner.finish(Ok(())).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sqlite_persistence_fatal_overrides_success_and_retains_lock_until_reap() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = crate::plugin_dir::PluginDir::open(dir.path()).unwrap();
    let store = wal_store(&dir).await;
    let mut f = Fixture::new(&dir);
    f.start(&store).await;
    let (unblock, blocked) = std::sync::mpsc::channel();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let gc = tokio::spawn(async move {
        entered.send(()).unwrap();
        let _ = blocked.recv();
    });
    let domain = f.owner.domain.as_ref().unwrap();
    domain.register_fixture_gc(gc);
    domain.delay_fixture_gc_handoff(Duration::from_millis(100));
    let reaped = domain.reaped_witness();
    ready.await.unwrap();

    let result = f.owner.finish(Ok(())).await;
    drop(f.owner);
    assert!(
        ControllerLock::acquire(&plugins).is_err(),
        "unreaped owner still holds the Controller lock"
    );
    unblock.send(()).unwrap();
    tokio::time::timeout(WATCHDOG, reaped).await.unwrap();
    assert_eq!(
        result
            .unwrap_err()
            .downcast_ref::<FatalPersistenceTeardown>(),
        Some(&FatalPersistenceTeardown::NativeGc)
    );
    ControllerLock::acquire(&plugins).unwrap();
}

#[tokio::test]
async fn sqlite_persistence_claim_keeps_scoped_main_timeout_classification() {
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    let id = pending_purge(&store, "sess-purge-acquire-timeout").await;
    let mut f = Fixture::new(&dir);
    f.start(&store).await;
    let TestPool::Sqlite(pool) = store.test_pool() else {
        panic!("expected SQLite");
    };
    let mut held = Vec::new();
    for _ in 0..pool.options().get_max_connections() {
        held.push(pool.acquire().await.unwrap());
    }
    let errors = Arc::new(ErrorCounters::default());
    let claims = f.owner.domain.as_ref().unwrap().claims();
    let result = errors
        .scope(PoolLane::Main.scope(claims.claim(
            &store,
            &id,
            chrono::Utc::now().timestamp_millis() + 1000,
            PURGE_CLAIM_LEASE_MS,
        )))
        .await
        .unwrap();
    assert!(result.is_err());
    let observed = errors.drain();
    assert_eq!(observed.pool_timed_out, [1, 0, 0, 0]);
    assert_eq!((observed.busy, observed.busy_snapshot), (0, 0));
    drop(held);
    f.owner.finish(Ok(())).await.unwrap();
}

/// A busy database during the start: the first read gets a connection, and the list of
/// the moved sessions gets none. Without that list there is no store writer, so there is
/// no start either.
#[tokio::test]
async fn sqlite_persistence_a_start_that_cannot_list_the_moved_sessions_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    let mut f = Fixture::new(&dir);
    let TestPool::Sqlite(pool) = store.test_pool() else {
        panic!("expected SQLite");
    };
    let mut held = Vec::new();
    for _ in 0..pool.options().get_max_connections() {
        held.push(pool.acquire().await.unwrap());
    }
    // The pool serves those who wait in their order: the first read of the start, and
    // then this test again.
    let (started, last) = tokio::join!(biased; f.try_start(&store), async {
        let next = pool.acquire();
        tokio::pin!(next);
        assert!(futures::poll!(next.as_mut()).is_pending());
        held.pop();
        next.await.unwrap()
    });
    assert!(started.is_err(), "it goes on without a store writer");
    assert!(f.owner.domain.is_none());
    drop((held, last));
    f.owner.finish(Ok(())).await.unwrap();
}

/// The scopes around the writer take its future by value, so each of them needs its size
/// on the stack again.
#[test]
fn the_scopes_around_the_store_writer_move_a_small_future() {
    use super::super::background_jobs::{moved_lane::MovedLane, run_store_writer_with_floors};
    fn size<F>(
        _: impl FnOnce(
            Store,
            crate::core::StoreReceiver,
            Arc<PersistenceHealth>,
            watch::Receiver<bool>,
            Option<crate::core::StoreAckSink>,
            Vec<(String, u64)>,
            Option<MovedLane>,
        ) -> F,
    ) -> usize {
        std::mem::size_of::<F>()
    }
    let writer = size(run_store_writer_with_floors);
    assert!(writer <= 4 * 1024, "{writer} bytes");
}

#[tokio::test]
async fn sqlite_persistence_memory_store_keeps_primary_placement() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut f = Fixture::new(&dir);
    f.start(&store).await;
    assert!(f.owner.domain.is_none());
    let ack = f.hub.store_barrier().unwrap();
    f.owner.finish(Ok(())).await.unwrap();
    assert!(ack.await.unwrap().unwrap());
}

/// A dispatcher that never ends takes only its share of the stop. Every write
/// that was queued, up to the last place of a full queue, is stored.
#[tokio::test]
async fn sqlite_persistence_a_hanging_dispatcher_leaves_the_writer_its_time() {
    const PLACES: usize = 64;
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    let id = "sess-drain-fixture";
    store.insert_session(&session(id)).await.unwrap();
    let mut f = Fixture::with_queue(&dir, PLACES);
    // Nothing takes the writes until the queue is full.
    let key = |seq| format!("{PROVIDER_UPDATE_FAILURE_PREFIX}stop-{seq}");
    let write = |seq| {
        f.sink.send(StoreWrite::PutSetting {
            key: key(seq),
            value: serde_json::json!(seq),
        })
    };
    let writes = (0..).take_while(|seq| write(*seq)).count();
    assert!(writes >= PLACES, "{writes}");
    f.start(&store).await;

    let state = crate::server::peer_notices::tests::fixture().await;
    let (signal, shutdown) = watch::channel(false);
    let stop = StopDeadline::new(shutdown);
    let running = Arc::new(());
    let dispatch = Arc::clone(&running);
    let dispatcher = tokio::spawn(async move {
        let _dispatch = dispatch;
        std::future::pending::<()>().await;
    });
    let tasks = controller_tasks(&state.state, dispatcher);
    let began = std::time::Instant::now();
    signal.send_replace(true);
    // Requests that never end, as in `serve`.
    let serving = stop.within(SERVING, "serving", std::future::pending::<()>());
    assert_eq!(serving.await, None);
    tasks.shutdown(&stop).await;
    let before_writer = began.elapsed();
    f.owner.finish(Ok(())).await.unwrap();

    assert!(before_writer >= SERVING, "{before_writer:?}");
    assert!(
        // The writer still has its whole time before the process is killed.
        before_writer < TASKS + Duration::from_secs(3),
        "{before_writer:?}"
    );
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(Arc::strong_count(&running), 1, "the dispatcher still runs");
    for seq in 0..writes {
        let stored = store.get_setting(&key(seq)).await.unwrap();
        assert_eq!(stored, Some(serde_json::json!(seq)), "{seq} of {writes}");
    }
}

/// Nothing waits for the deadline when nothing hangs.
#[tokio::test]
async fn a_stop_without_open_work_takes_no_time() {
    let state = crate::server::peer_notices::tests::fixture().await;
    let (signal, shutdown) = watch::channel(false);
    let stop = StopDeadline::new(shutdown);
    let tasks = controller_tasks(&state.state, tokio::spawn(async {}));
    signal.send_replace(true);
    let began = std::time::Instant::now();
    assert_eq!(stop.within(SERVING, "serving", async { 1 }).await, Some(1));
    tasks.shutdown(&stop).await;
    assert!(
        // Every deadline of the stop is later.
        began.elapsed() < Duration::from_secs(5),
        "{:?}",
        began.elapsed()
    );
}

/// Before the signal a step may take as long as it wants, and its share counts
/// from the signal.
#[tokio::test(start_paused = true)]
async fn the_deadline_counts_from_the_signal() {
    let (signal, shutdown) = watch::channel(false);
    let stop = StopDeadline::new(shutdown);
    let step = stop.within(SERVING, "serving", std::future::pending::<()>());
    tokio::pin!(step);
    let hour = Duration::from_secs(3_600);
    assert!(tokio::time::timeout(hour, &mut step).await.is_err());
    let began = tokio::time::Instant::now();
    signal.send_replace(true);
    assert_eq!(step.await, None);
    assert_eq!(began.elapsed().as_secs(), SERVING.as_secs());
    let late = stop.within(TASKS, "tasks", std::future::pending::<()>());
    assert_eq!(late.await, None);
    assert_eq!(began.elapsed().as_secs(), TASKS.as_secs());
}

fn controller_tasks(
    state: &Arc<AppState>,
    dispatcher_task: JoinHandle<()>,
) -> crate::server::startup_tasks::ControllerTasks {
    let idle = || tokio::spawn(std::future::pending::<()>());
    crate::server::startup_tasks::ControllerTasks {
        hub: state.hub.clone(),
        scheduler_task: idle(),
        automations_task: idle(),
        reset_task: idle(),
        runtime_reconciliation_task: idle(),
        web_push_task: idle(),
        dispatcher_task,
        machine_presence_task: Some(idle()),
        telemetry_shutdown: state.observability.clone(),
    }
}
