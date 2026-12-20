use super::*;
use sqlx::{
    Connection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use std::time::Duration;

async fn execute(conn: &mut sqlx::SqliteConnection, sql: &'static str) {
    sqlx::query(sql).execute(conn).await.unwrap();
}
async fn memory(observer: &Arc<Observer>) -> sqlx::SqliteConnection {
    let mut conn = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    observer.install(&mut conn).await;
    conn
}

#[tokio::test]
async fn sqlite_observe_slow_acquire_carries_source_callsite() {
    use std::io::Write;
    use tracing_subscriber::prelude::*;
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = Log::default();
    let subscriber = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer({
                    let log = log.clone();
                    move || log.clone()
                }),
        )
        .with(OriginLayer);
    let _guard = tracing::subscriber::set_default(subscriber);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_slow_threshold(Duration::from_millis(1))
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let held = pool.acquire().await.unwrap();
    let expected_line = line!() + 1;
    let site = std::panic::Location::caller();
    let scope = PoolLane::ControlRead
        .scope(async { ErrorScope::for_store(site) })
        .await;
    let wait = scope.run(sqlx::query_scalar::<_, i64>("SELECT 1").fetch_one(&pool));
    let release = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        drop(held);
    };
    let (answer, ()) = tokio::join!(wait, release);
    assert_eq!(answer.unwrap(), 1);
    let bytes = log.0.lock().unwrap();
    let output = String::from_utf8_lossy(&bytes);
    let warning = output
        .lines()
        .find(|line| {
            line.contains("time to acquire exceeded slow threshold")
                && line.contains("sqlite_error_scope")
        })
        .expect("fixture should exercise SQLx's actual pool acquisition warning");
    assert!(
        warning.contains(&format!("source_file=\"{}\"", file!())),
        "{warning}"
    );
    assert!(
        warning.contains(&format!("source_line={expected_line}")),
        "{warning}"
    );
    assert!(warning.contains("pool_lane=\"control_read\""), "{warning}");
}
fn snapshot(observer: &Observer) -> Snapshot {
    let mut result = Snapshot::default();
    for conn in observer
        .connections
        .lock()
        .unwrap()
        .iter()
        .filter_map(Weak::upgrade)
    {
        conn.drain(&mut result);
    }
    result
}
fn holder(observer: &Observer) -> holder::Holder {
    observer.holder.read()
}

#[tokio::test]
async fn sqlite_observe_reader_handoff_is_not_sql_or_a_previous_lease() {
    let file = std::env::temp_dir().join(format!(
        "sqlite-observe-reader-handoff-{}-{}.sqlite",
        std::process::id(),
        NEXT.fetch_add(1, Relaxed),
    ));
    let mut writer = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&file)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await
    .unwrap();
    execute(&mut writer, "CREATE TABLE t(x INTEGER)").await;
    execute(&mut writer, "INSERT INTO t VALUES (1)").await;
    let observer = Observer::new_reader("reader-handoff::control_read".into());
    let install = observer.clone();
    let checkout = observer.clone();
    let returned = observer.clone();
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let install = install.clone();
            Box::pin(async move {
                install.install(conn).await;
                Ok(())
            })
        })
        .before_acquire(move |_, _| {
            checkout.observe_reader_checkout();
            Box::pin(std::future::ready(Ok(true)))
        })
        .after_release(move |_, _| {
            returned.observe_reader_return();
            Box::pin(std::future::ready(Ok(true)))
        })
        .connect_with(SqliteConnectOptions::new().filename(&file).read_only(true))
        .await
        .unwrap();
    let mut reader = pool.acquire().await.unwrap();
    let values = sqlx::query_scalar::<_, i64>("SELECT x FROM t")
        .fetch_all(&mut *reader)
        .await
        .unwrap();
    assert_eq!(values, [1]);
    // Deliberately retain the reader after a completed SQLite statement.
    // This exercises the interval boundary, not the production scheduler.
    tokio::time::sleep(Duration::from_millis(650)).await;
    drop(reader);
    let next = pool.acquire().await.unwrap(); // after_release completed
    let snap = observer.drain();
    assert!(snap.sample.max_reader_return_ns.unwrap() >= 600_000_000);
    assert!(snap.rows.iter().all(|row| row.exec.sum_ns < 600_000_000));
    drop(next);
    let again = pool.acquire().await.unwrap();
    assert_eq!(observer.drain().sample.max_reader_return_ns, None);
    drop(again);
    pool.close().await;
    writer.close().await.unwrap();
    std::fs::remove_file(file).unwrap();
}

#[test]
fn sqlite_observe_count_based_schedule() {
    let expected = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100, 100, 100];
    for (n, delay) in expected.into_iter().enumerate() {
        assert_eq!(hooks::delay(n as i32, 15000), delay);
    }
    for limit in [0, 1, 2, 100, 250, 15000] {
        let waits: Vec<_> = (0..1000)
            .map(|i| hooks::delay(i, limit))
            .take_while(|d| *d > 0)
            .collect();
        assert_eq!(waits.iter().sum::<u32>(), limit);
    }
    assert_eq!(hooks::delay(12, 250), 0);
    assert_eq!(hooks::delay(11, 250), 22);
}

#[tokio::test]
async fn sqlite_observe_transaction_state_and_idle() {
    let observer = Observer::new("test".into());
    let mut conn = memory(&observer).await;
    execute(&mut conn, "CREATE TABLE t (x INTEGER)").await;
    snapshot(&observer);
    execute(&mut conn, "BEGIN IMMEDIATE").await;
    let begin = holder(&observer);
    assert_eq!(
        begin.fingerprint,
        stats::Fingerprint::hash(b"BEGIN IMMEDIATE")
    );
    {
        let _timer = ActionTimer::start(&mut conn).await;
        tokio::time::sleep(Duration::from_millis(510)).await;
    }
    execute(&mut conn, "INSERT INTO t VALUES (1)").await;
    execute(&mut conn, "COMMIT").await;
    assert_eq!(holder(&observer), holder::Holder::default());
    let data = snapshot(&observer);
    let outlier = data.outliers.iter().find(|o| o.kind == "hold").unwrap();
    assert!(outlier.idle_ms >= 500.0);
    assert!(outlier.action_ms >= 500.0 && outlier.action_ms <= outlier.idle_ms);
    assert_eq!(outlier.stmt_count, 3);
    execute(&mut conn, "BEGIN").await;
    execute(&mut conn, "SELECT x FROM t").await;
    assert_eq!(holder(&observer).connection, 0);
    execute(&mut conn, "ROLLBACK").await;
    execute(&mut conn, "BEGIN").await;
    execute(&mut conn, "UPDATE t SET x=2").await;
    assert_ne!(holder(&observer).connection, 0);
    execute(&mut conn, "ROLLBACK").await;
    assert_eq!(holder(&observer).connection, 0);
    assert_eq!(
        snapshot(&observer)
            .rows
            .iter()
            .map(|r| r.hold.count())
            .sum::<u64>(),
        1
    );
}

#[tokio::test]
async fn sqlite_observe_contention_and_snapshot() {
    let errors = Arc::new(ErrorCounters::default());
    errors
        .scope(async {
            use tracing_subscriber::prelude::*;
            let _default =
                tracing::subscriber::set_default(tracing_subscriber::registry().with(OriginLayer));
            let file = std::env::temp_dir().join(format!(
                "sqlite-observe-{}-{}.db",
                std::process::id(),
                NEXT.fetch_add(1, Relaxed)
            ));
            let options = SqliteConnectOptions::new()
                .filename(&file)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(15));
            let obs = Observer::new("contention".into());
            let mut a = sqlx::SqliteConnection::connect_with(&options)
                .await
                .unwrap();
            let mut b = sqlx::SqliteConnection::connect_with(&options)
                .await
                .unwrap();
            obs.install(&mut a).await;
            obs.install(&mut b).await;
            execute(&mut a, "CREATE TABLE t (x INTEGER)").await;
            snapshot(&obs);
            execute(&mut a, "BEGIN IMMEDIATE").await;
            let held = holder(&obs);
            let release = async {
                tokio::time::sleep(Duration::from_millis(1100)).await;
                execute(&mut a, "COMMIT").await;
            };
            let waiter = execute(&mut b, "INSERT INTO t VALUES (1)");
            tokio::join!(release, waiter);
            let snap = snapshot(&obs);
            let wait = snap.outliers.iter().find(|o| o.kind == "wait").unwrap();
            assert_eq!(wait.holder_connection, held.connection);
            assert_eq!(wait.holder_fingerprint, held.fingerprint);
            assert!(wait.wait_ms >= 1000.0);
            execute(&mut a, "BEGIN IMMEDIATE").await;
            let state = obs.connections.lock().unwrap()[1].upgrade().unwrap();
            state.timeout.store(25, Relaxed);
            let prior_busy = errors.busy.load(Relaxed);
            let error = ErrorScope::new()
                .run(sqlx::query("INSERT INTO t VALUES (2)").execute(&mut b))
                .await
                .unwrap_err();
            assert_eq!(errors.busy.load(Relaxed), prior_busy);
            assert_eq!(
                error.as_database_error().unwrap().code().as_deref(),
                Some("5")
            );
            let snap = snapshot(&obs);
            assert_eq!(snap.rows.iter().map(|r| r.timed_out).sum::<u64>(), 1);
            assert_eq!(snap.rows.iter().map(|r| r.hold.count()).sum::<u64>(), 0);
            assert_eq!(holder(&obs).connection, held.connection);
            execute(&mut a, "COMMIT").await;
            execute(&mut b, "BEGIN").await;
            execute(&mut b, "SELECT x FROM t").await;
            execute(&mut a, "UPDATE t SET x=3").await;
            let prior = errors.snapshot.load(Relaxed);
            let error = ErrorScope::new()
                .run(sqlx::query("UPDATE t SET x=4").execute(&mut b))
                .await
                .unwrap_err();
            assert_eq!(
                error.as_database_error().unwrap().code().as_deref(),
                Some("517")
            );
            assert_eq!(errors.snapshot.load(Relaxed), prior + 1);
            a.close().await.unwrap();
            b.close().await.unwrap();
            std::fs::remove_file(file).unwrap();
        })
        .await;
}

#[tokio::test]
async fn sqlite_observe_timeout_guard_and_origin() {
    use tracing_subscriber::prelude::*;
    let subscriber = tracing_subscriber::registry().with(OriginLayer);
    let _default = tracing::subscriber::set_default(subscriber);
    let obs = Observer::new("guard".into());
    let installer = obs.clone();
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let obs = installer.clone();
            Box::pin(async move {
                obs.install(conn).await;
                Ok(())
            })
        })
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let state = obs.connections.lock().unwrap()[0].upgrade().unwrap();
    obs.install(&mut conn).await;
    assert_eq!(obs.connections.lock().unwrap().len(), 1);
    {
        let _guard = BusyTimeoutGuard::new(&mut conn, Duration::from_millis(250))
            .await
            .unwrap();
        assert_eq!(state.timeout.load(Relaxed), 250);
    }
    assert_eq!(state.timeout.load(Relaxed), 15000);
    origin(
        "test::origin",
        execute(&mut conn, "CREATE TABLE t (x TEXT)"),
    )
    .await;
    origin("test::origin", async {
        sqlx::query("INSERT INTO t VALUES (?)")
            .bind("bound-value-not-in-output")
            .execute(&mut *conn)
            .await
            .unwrap();
    })
    .await;
    origin("test::holder_a", execute(&mut conn, "BEGIN IMMEDIATE")).await;
    let a = holder(&obs);
    execute(&mut conn, "ROLLBACK").await;
    origin("test::holder_b", execute(&mut conn, "BEGIN IMMEDIATE")).await;
    let b = holder(&obs);
    execute(&mut conn, "ROLLBACK").await;
    assert_eq!(a.fingerprint, b.fingerprint);
    assert_ne!(a.key_index, b.key_index);
    assert_eq!(
        stats::label(&state.key_for(a.key_index, a.fingerprint).unwrap().origin),
        "test::holder_a"
    );
    assert_eq!(
        stats::label(&state.key_for(b.key_index, b.fingerprint).unwrap().origin),
        "test::holder_b"
    );
    let data = snapshot(&obs);
    assert!(data.rows.iter().any(|r| r.origin == "test::origin"));
    assert!(!format!("{:?}", data.rows).contains("bound-value-not-in-output"));
}

#[test]
fn sqlite_observe_seqlock_stress() {
    let slot = Arc::new(holder::Slot::default());
    std::thread::scope(|s| {
        for id in 1..=4 {
            let slot = slot.clone();
            s.spawn(move || {
                for _ in 0..10000 {
                    slot.publish(holder::Holder {
                        connection: id,
                        fingerprint: id * 2,
                        start_ns: id * 3,
                        key_index: id * 4,
                        key: Default::default(),
                    });
                    slot.clear(id);
                }
            });
        }
        for _ in 0..100000 {
            let h = slot.read();
            assert_eq!(h.fingerprint, h.connection * 2);
            assert_eq!(h.start_ns, h.connection * 3);
            assert_eq!(h.key_index, h.connection * 4);
        }
    });
    assert_eq!(slot.read(), holder::Holder::default());
}

#[tokio::test]
async fn sqlite_observe_close_stress() {
    let obs = Observer::new("close".into());
    for _ in 0..1000 {
        let mut conn = memory(&obs).await;
        execute(&mut conn, "BEGIN IMMEDIATE").await;
        conn.close().await.unwrap();
        assert_eq!(holder(&obs).connection, 0);
        assert!(obs.retired.pop().is_some());
        obs.connections
            .lock()
            .unwrap()
            .retain(|c| c.strong_count() > 0);
    }
}

// Linux process CPU ticks capture both the SQLx worker and caller, avoiding
// the most severe wall-clock scheduler noise on a shared benchmark host.
fn process_cpu_ticks() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_ascii_whitespace().skip(11);
    let user = fields.next()?.parse::<u64>().ok()?;
    let system = fields.next()?.parse::<u64>().ok()?;
    Some(user + system)
}

#[tokio::test]
#[ignore = "timing benchmark; run explicitly on an unloaded host"]
async fn sqlite_observe_overhead_benchmark() {
    for observed in [false, true, true, false, false, true] {
        let obs = Observer::new("bench".into());
        let mut conn = sqlx::SqliteConnection::connect("sqlite::memory:")
            .await
            .unwrap();
        if observed {
            obs.install(&mut conn).await;
        }
        execute(&mut conn, "CREATE TABLE t (x INTEGER)").await;
        execute(&mut conn, "INSERT INTO t VALUES (0)").await;
        let cpu_start = process_cpu_ticks();
        let start = Instant::now();
        for _ in 0..100000 {
            sqlx::query("UPDATE t SET x=x+1")
                .execute(&mut conn)
                .await
                .unwrap();
        }
        eprintln!(
            "sqlite-observe benchmark observed={observed} 100000 updates elapsed={:?} cpu_ticks={:?}",
            start.elapsed(),
            process_cpu_ticks()
                .zip(cpu_start)
                .map(|(end, start)| end - start)
        );
    }
}

#[test]
fn sqlite_observe_no_store_pragma_can_replace_the_handler() {
    fn inspect(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                inspect(&path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !source.to_ascii_lowercase().contains("pragma busy_timeout"),
                    "busy timeout PRAGMA outside observing guard: {}",
                    path.display()
                );
            }
        }
    }
    inspect(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/src/store"));
}

/// Intercept only the sleep of a test-only, non-default VFS. SQLite's real
/// default handler runs the full 15 s retry schedule without wall-clock
/// sleeps; the production handler's pure schedule can be compared exactly.
#[test]
fn sqlite_observe_matches_bundled_default_retry_count() {
    use libsqlite3_sys as ffi;
    use std::{ffi::CString, ptr};
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static MICROS: AtomicU64 = AtomicU64::new(0);
    unsafe extern "C" fn sleep(_vfs: *mut ffi::sqlite3_vfs, micros: i32) -> i32 {
        std::panic::catch_unwind(|| {
            CALLS.fetch_add(1, Relaxed);
            MICROS.fetch_add(micros as u64, Relaxed);
            micros
        })
        .unwrap_or(0)
    }
    struct Vfs(Box<ffi::sqlite3_vfs>);
    impl Drop for Vfs {
        fn drop(&mut self) {
            // SAFETY: all our handles have already closed.
            unsafe {
                ffi::sqlite3_vfs_unregister(self.0.as_mut());
            }
        }
    }
    struct Db(*mut ffi::sqlite3);
    impl Drop for Db {
        fn drop(&mut self) {
            unsafe {
                ffi::sqlite3_close(self.0);
            }
        }
    }
    impl Db {
        fn open(path: &CString) -> Self {
            let mut db = ptr::null_mut();
            let rc = unsafe {
                ffi::sqlite3_open_v2(
                    path.as_ptr(),
                    &mut db,
                    ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE,
                    c"sqlite-observe-schedule-test".as_ptr(),
                )
            };
            let db = Self(db);
            assert_eq!(rc, ffi::SQLITE_OK);
            db
        }
        fn exec(&self, sql: &str) -> i32 {
            let sql = CString::new(sql).unwrap();
            unsafe {
                ffi::sqlite3_exec(self.0, sql.as_ptr(), None, ptr::null_mut(), ptr::null_mut())
            }
        }
    }
    let path = std::env::temp_dir().join(format!(
        "sqlite-observe-retry-{}-{}.db",
        std::process::id(),
        NEXT.fetch_add(1, Relaxed)
    ));
    let filename = CString::new(path.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: copy the system VFS's function table and application data. The
    // registered Box outlives both DB handles and does not replace the system
    // default. Only our test calls the replacement sleep function.
    let default = unsafe { ffi::sqlite3_vfs_find(ptr::null()) };
    assert!(!default.is_null());
    let mut vfs = Vfs(Box::new(unsafe { *default }));
    vfs.0.zName = c"sqlite-observe-schedule-test".as_ptr();
    vfs.0.xSleep = Some(sleep);
    vfs.0.pNext = ptr::null_mut();
    assert_eq!(
        unsafe { ffi::sqlite3_vfs_register(vfs.0.as_mut(), 0) },
        ffi::SQLITE_OK
    );
    let a = Db::open(&filename);
    let b = Db::open(&filename);
    assert_eq!(
        a.exec("PRAGMA journal_mode=WAL; CREATE TABLE t(x); BEGIN IMMEDIATE"),
        ffi::SQLITE_OK
    );
    assert_eq!(
        unsafe { ffi::sqlite3_busy_timeout(b.0, 15000) },
        ffi::SQLITE_OK
    );
    CALLS.store(0, Relaxed);
    MICROS.store(0, Relaxed);
    assert_eq!(b.exec("INSERT INTO t VALUES (1)"), ffi::SQLITE_BUSY);
    let waits: Vec<_> = (0..)
        .map(|n| hooks::delay(n, 15000))
        .take_while(|n| *n > 0)
        .collect();
    assert_eq!(CALLS.load(Relaxed), waits.len() as u64);
    assert_eq!(
        MICROS.load(Relaxed),
        u64::from(waits.iter().sum::<u32>()) * 1000
    );
    drop(b);
    drop(a);
    drop(vfs);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn sqlite_observe_returning_never_publishes_phantom_holder() {
    let obs = Observer::new("returning".into());
    let mut conn = memory(&obs).await;
    execute(&mut conn, "CREATE TABLE t(x INTEGER)").await;
    snapshot(&obs);
    for optional in [false, true] {
        if optional {
            sqlx::query("INSERT INTO t VALUES (1) RETURNING x")
                .fetch_optional(&mut conn)
                .await
                .unwrap();
        } else {
            sqlx::query("INSERT INTO t VALUES (1) RETURNING x")
                .fetch_one(&mut conn)
                .await
                .unwrap();
        }
        assert_eq!(
            holder(&obs).connection,
            0,
            "RETURNING itself must not publish a holder"
        );
        tokio::time::sleep(Duration::from_millis(510)).await;
        execute(&mut conn, "SELECT x FROM t").await;
        assert_eq!(holder(&obs).connection, 0);
        let snap = snapshot(&obs);
        assert!(snap.outliers.iter().all(|o| o.idle_ms == 0.0));
        assert_eq!(
            snap.rows
                .iter()
                .filter(|r| r.summary.starts_with("SELECT"))
                .map(|r| r.hold.count())
                .sum::<u64>(),
            0
        );
        assert_eq!(snap.rows.iter().map(|r| r.hold.count()).sum::<u64>(), 1);
    }
}

#[test]
fn sqlite_observe_saturation_requires_full_pool() {
    let mut sample = PoolSample::default();
    sample.record(0, 0, 12, true);
    sample.record(1, 0, 12, false);
    sample.record(12, 1, 12, true);
    assert_eq!(sample.saturated, 0);
    sample.record(12, 0, 12, true);
    assert_eq!(sample.saturated, 1);
    assert_eq!(sample.observed_seconds, 3);
    assert_eq!(sample.sampled_seconds, 4);
}

#[test]
fn sqlite_observe_slow_filter_only_on_observed_worker() {
    use tracing_subscriber::{Layer, layer::SubscriberExt};
    struct Count(Arc<AtomicU64>);
    impl<S: tracing::Subscriber> Layer<S> for Count {
        fn on_event(&self, _: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
            self.0.fetch_add(1, Relaxed);
        }
    }
    std::thread::Builder::new()
        .name("sqlx-sqlite-worker-test".into())
        .spawn(|| {
            let count = Arc::new(AtomicU64::new(0));
            let subscriber = tracing_subscriber::registry().with(Count(count.clone()).with_filter(
                tracing_subscriber::filter::DynFilterFn::new(|meta, _| !suppress_slow_log(meta)),
            ));
            let _default = tracing::subscriber::set_default(subscriber);
            let slow = || tracing::warn!(target:"sqlx::query",slow_threshold=1,"slow statement");
            slow();
            OBSERVED_WORKER.with(|v| v.set(true));
            slow();
            tracing::warn!(target:"other","unrelated log");
            OBSERVED_WORKER.with(|v| v.set(false));
            slow();
            assert_eq!(count.load(Relaxed), 3);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[tokio::test]
async fn sqlite_observe_busy_without_handler_is_counted() {
    let errors = Arc::new(ErrorCounters::default());
    errors
        .scope(async {
            use tracing_subscriber::prelude::*;
            let _default =
                tracing::subscriber::set_default(tracing_subscriber::registry().with(OriginLayer));
            let file = std::env::temp_dir().join(format!(
                "sqlite-observe-deadlock-{}-{}.db",
                std::process::id(),
                NEXT.fetch_add(1, Relaxed)
            ));
            let options = SqliteConnectOptions::new()
                .filename(&file)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Delete);
            let obs = Observer::new("busy".into());
            let mut a = sqlx::SqliteConnection::connect_with(&options)
                .await
                .unwrap();
            let mut b = sqlx::SqliteConnection::connect_with(&options)
                .await
                .unwrap();
            obs.install(&mut a).await;
            obs.install(&mut b).await;
            execute(&mut a, "CREATE TABLE t(x INTEGER)").await;
            execute(&mut a, "INSERT INTO t VALUES(1)").await;
            execute(&mut a, "BEGIN").await;
            execute(&mut a, "SELECT x FROM t").await;
            execute(&mut b, "BEGIN IMMEDIATE").await;
            execute(&mut b, "UPDATE t SET x=2").await;
            let prior = errors.busy.load(Relaxed);
            let error = ErrorScope::new()
                .run(sqlx::query("UPDATE t SET x=3").execute(&mut a))
                .await
                .unwrap_err();
            assert_eq!(
                error.as_database_error().unwrap().code().as_deref(),
                Some("5")
            );
            assert_eq!(errors.busy.load(Relaxed), prior + 1);
            assert_eq!(
                snapshot(&obs).rows.iter().map(|r| r.timed_out).sum::<u64>(),
                0
            );
            execute(&mut a, "ROLLBACK").await;
            execute(&mut b, "ROLLBACK").await;
            a.close().await.unwrap();
            b.close().await.unwrap();
            std::fs::remove_file(file).unwrap();
        })
        .await;
}

#[test]
fn sqlite_observe_process_counters_are_not_drained_with_pools() {
    let errors = ErrorCounters::default();
    errors.busy.store(2, Relaxed);
    errors.snapshot.store(3, Relaxed);
    let a = Observer::new("a".into());
    let b = Observer::new("b".into());
    a.drain();
    b.drain();
    assert_eq!(
        errors.drain(),
        ProcessErrors {
            busy: 2,
            busy_snapshot: 3,
            ..Default::default()
        }
    );
    assert_eq!(errors.drain(), ProcessErrors::default());
}

#[tokio::test]
async fn sqlite_observe_connect_in_progress_is_not_missing() {
    let observer = Observer::new("connecting".into());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .after_connect({
            let observer = observer.clone();
            let entered = entered.clone();
            let release = release.clone();
            move |conn, _| {
                let (observer, entered, release) =
                    (observer.clone(), entered.clone(), release.clone());
                Box::pin(async move {
                    entered.notify_one();
                    release.notified().await;
                    observer.install(conn).await;
                    Ok(())
                })
            }
        })
        .connect_lazy("sqlite::memory:")
        .unwrap();
    let acquiring = tokio::spawn({
        let pool = pool.clone();
        async move { pool.acquire().await.unwrap() }
    });
    entered.notified().await;
    assert_eq!(pool.size(), 1);
    assert!(observer.connections.lock().unwrap().is_empty());
    assert!(observer.fully_observed());
    release.notify_one();
    let conn = acquiring.await.unwrap();
    assert!(observer.fully_observed());
    drop(conn);
    pool.close().await;
    assert!(observer.fully_observed());
    observer.install_failed.store(true, Release);
    assert!(!observer.fully_observed());
}

#[tokio::test]
async fn sqlite_observe_action_guard_unwind_and_no_leak() {
    let observer = Observer::new("action".into());
    let mut conn = memory(&observer).await;
    execute(&mut conn, "BEGIN IMMEDIATE").await;
    let state = hooks::connection_state(&mut conn).await.unwrap().unwrap();
    let timer = ActionTimer::start(&mut conn).await;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _timer = timer;
        std::thread::sleep(Duration::from_millis(1));
        panic!("action failed");
    }));
    assert!(result.is_err());
    assert!(state.action_ns.load(Relaxed) >= 1_000_000);
    execute(&mut conn, "ROLLBACK").await;
    execute(&mut conn, "BEGIN IMMEDIATE").await;
    assert_eq!(state.action_ns.load(Relaxed), 0);
    execute(&mut conn, "ROLLBACK").await;
}

#[tokio::test]
async fn sqlite_observe_labeled_begin_reaches_holder() {
    use tracing_subscriber::prelude::*;
    let _default =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(OriginLayer));
    let observer = Observer::new("labeled-begin".into());
    let installer = observer.clone();
    let pool = ::sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let installer = installer.clone();
            Box::pin(async move {
                installer.install(conn).await;
                Ok(())
            })
        })
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let tx = query_origin("test::begin", pool.begin_with("BEGIN IMMEDIATE"))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(
        observer
            .drain()
            .rows
            .iter()
            .any(|row| { row.origin == "test::begin" && row.hold.count() == 1 })
    );
}

#[tokio::test]
async fn sqlite_observe_terminal_pool_timeouts_are_not_busy_and_keep_lane() {
    let counters = Arc::new(ErrorCounters::default());
    counters
        .scope(async {
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .acquire_timeout(Duration::from_millis(50))
                .connect("sqlite::memory:")
                .await
                .unwrap();
            let held = pool.acquire().await.unwrap();
            for lane in PoolLane::ALL {
                let result = lane
                    .scope(async {
                        let scope = if lane == PoolLane::Unknown {
                            ErrorScope::new()
                        } else {
                            ErrorScope::for_store(std::panic::Location::caller())
                        };
                        scope
                            .run(sqlx::query_scalar::<_, i64>("SELECT 1").fetch_one(&pool))
                            .await
                    })
                    .await;
                assert!(matches!(result, Err(sqlx::Error::PoolTimedOut)));
            }
            drop(held);
            assert_eq!(
                counters.drain(),
                ProcessErrors {
                    pool_timed_out: [1; 4],
                    ..Default::default()
                }
            );
        })
        .await;
}
