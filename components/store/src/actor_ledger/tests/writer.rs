use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct Rows;

impl CoreTables for Rows {
    const NAME: &'static str = "rows";
    const STEPS: &'static [&'static str] =
        &["CREATE TABLE core_rows_log (id INTEGER PRIMARY KEY, body BLOB NOT NULL) STRICT"];
}

const BACKGROUND: WriteClass = WriteClass::Background { bytes: 100 };

fn ledger(path: &Path) -> Result<Ledger> {
    let ledger = Ledger::start(HomeWriter::open(path, 10, 1 << 20, Startup::Live, EMPTY)?);
    ledger.install_core::<Rows>()?;
    Ok(ledger)
}

fn insert(home: &mut HomeWriter, body: &[u8]) -> Result<()> {
    home.core::<Rows, _>(|tx| {
        tx.execute("INSERT INTO core_rows_log(body) VALUES(?)", [body])?;
        Ok(())
    })
}

fn bodies(ledger: &Ledger) -> Result<String> {
    ledger.read(|db| {
        Ok(db.query_row(
            "SELECT coalesce(group_concat(CAST(body AS TEXT),''),'') FROM
             (SELECT body FROM core_rows_log ORDER BY id)",
            [],
            |row| row.get(0),
        )?)
    })
}

/// Occupy the writer until the returned sender is used or dropped.
fn hold(ledger: &Ledger) -> Result<(mpsc::Sender<()>, thread::JoinHandle<Result<()>>)> {
    let (release, wait) = mpsc::channel();
    let (busy, entered) = mpsc::channel();
    let ledger = ledger.clone();
    let holding = thread::spawn(move || {
        ledger.write(WriteClass::Control, move |_| {
            busy.send(())?;
            let _ = wait.recv();
            Ok(())
        })
    });
    entered.recv()?;
    Ok((release, holding))
}

#[tokio::test]
async fn waiting_jobs_share_one_commit_and_commands_go_first() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    let commits = Arc::new(AtomicUsize::new(0));
    let counter = commits.clone();
    ledger.write(WriteClass::Control, move |home| {
        home.db.commit_hook(Some(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            false
        }))?;
        Ok(())
    })?;
    let (release, holding) = hold(&ledger)?;
    commits.store(0, Ordering::SeqCst);
    let write = |class, body: &'static str| {
        ledger.write_async(class, move |home| {
            insert(home, body.as_bytes())?;
            match body {
                "refused" => anyhow::bail!("refused"),
                "panic" => panic!("a job panics"),
                _ => Ok(body),
            }
        })
    };
    let results = tokio::join!(
        write(BACKGROUND, "a"),
        write(BACKGROUND, "refused"),
        write(WriteClass::Command, "C"),
        write(BACKGROUND, "panic"),
        write(BACKGROUND, "b"),
        async {
            tokio::task::yield_now().await;
            // Nothing is visible, or acknowledged, before the commit.
            assert_eq!(bodies(&ledger).unwrap(), "");
            drop(release);
        }
    );
    assert_eq!(
        (results.0?, results.2?, results.4?),
        ("a", "C", "b"),
        "a neighbour's failure is not theirs"
    );
    assert_eq!(results.1.unwrap_err().to_string(), "refused");
    assert_eq!(results.3.unwrap_err().to_string(), "ledger write panicked");
    holding.join().unwrap()?;
    assert_eq!(bodies(&ledger)?, "Cab");
    // The commit that held the writer, and one for all of the others.
    assert!(commits.load(Ordering::SeqCst) <= 2);
    Ok(())
}

#[tokio::test]
async fn a_full_queue_refuses_commands_but_never_bookkeeping() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    let (release, holding) = hold(&ledger)?;
    let mut accepted = Vec::new();
    let refused = loop {
        let ledger = ledger.clone();
        let mut write = Box::pin(async move {
            let command = WriteClass::Command;
            ledger.write_async(command, |home| insert(home, b"c")).await
        });
        match futures::poll!(&mut write) {
            std::task::Poll::Ready(result) => break result.unwrap_err(),
            std::task::Poll::Pending => accepted.push(write),
        }
    };
    assert!(refused.is::<LedgerBusy>());
    assert_eq!(accepted.len(), 256);
    let big = WriteClass::Background { bytes: 16 << 20 };
    let mut background = Box::pin(ledger.write_async(big, |home| insert(home, b"b")));
    assert!(futures::poll!(&mut background).is_pending());
    let more = ledger.write_async(BACKGROUND, |home| insert(home, b"x"));
    assert!(more.await.unwrap_err().is::<LedgerBusy>());
    let mut control = Box::pin(ledger.write_async(WriteClass::Control, |home| insert(home, b"!")));
    assert!(futures::poll!(&mut control).is_pending());
    drop(release);
    for write in accepted {
        write.await?;
    }
    background.await?;
    control.await?;
    holding.join().unwrap()?;
    assert_eq!(bodies(&ledger)?, format!("{}!b", "c".repeat(256)));
    Ok(())
}

#[test]
fn a_lost_transaction_fails_everyone_in_it_and_nobody_after() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    let (release, holding) = hold(&ledger)?;
    let write = |body: &'static str| {
        let ledger = ledger.clone();
        let (queued, wait) = mpsc::channel::<()>();
        let job = thread::spawn(move || {
            drop(queued);
            ledger.write(WriteClass::Control, move |home| {
                insert(home, body.as_bytes())?;
                if body == "disk" {
                    // What SQLite does by itself when the disk is full.
                    home.db.execute_batch("ROLLBACK")?;
                }
                Ok(())
            })
        });
        let _ = wait.recv();
        thread::sleep(Duration::from_millis(100));
        job
    };
    let jobs = ["before", "disk", "after"].map(write);
    drop(release);
    let results = jobs.map(|job| job.join().unwrap().is_ok());
    assert_eq!(results, [false, false, true]);
    // This one was committed before the others had their turn.
    holding.join().unwrap()?;
    assert_eq!(bodies(&ledger)?, "after");
    Ok(())
}

#[tokio::test]
async fn closing_writes_what_was_accepted_and_frees_the_home() -> Result<()> {
    let dir = tempdir()?;
    let first = ledger(dir.path())?;
    let (release, holding) = hold(&first)?;
    for _ in 0..3 {
        // The caller gives up at once.
        let mut write = Box::pin(first.write_async(BACKGROUND, |home| insert(home, b"x")));
        assert!(futures::poll!(&mut write).is_pending());
    }
    drop(release);
    holding.join().unwrap()?;
    drop(first);
    assert_eq!(bodies(&ledger(dir.path())?)?, "xxx");
    Ok(())
}

#[test]
fn checkpoints_keep_up_and_survive_a_long_reader() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    let fill = |jobs: usize| -> Result<()> {
        for _ in 0..jobs {
            let class = WriteClass::Command;
            ledger.write(class, |home| insert(home, &vec![7; 1 << 20]))?;
        }
        Ok(())
    };
    let settled = |done: &dyn Fn(Checkpoint) -> bool| {
        for _ in 0..200 {
            if done(ledger.checkpoints().status()) {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    };
    // 40 MiB pass the 16 MiB threshold twice.
    fill(40)?;
    assert!(settled(
        &|now| now.checkpointed_frames > 0 || now.total_frames < 4096
    ));
    // A reader pins the WAL. Writes go on, and everything is copied later.
    let mut backup = ledger.backup()?;
    let tx = backup.db.transaction()?;
    let before: i64 = tx.query_row("SELECT count(*) FROM core_rows_log", [], |r| r.get(0))?;
    fill(40)?;
    let same: i64 = tx.query_row("SELECT count(*) FROM core_rows_log", [], |r| r.get(0))?;
    assert_eq!((before, same), (40, 40));
    drop(tx);
    drop(backup);
    assert_eq!(ledger.checkpoint()?.uncheckpointed_frames, 0);
    fill(1)?;
    assert!(ledger.checkpoints().status().total_frames < 1024);
    Ok(())
}

/// Something to prune in three steps.
fn expired_releases(ledger: &Ledger) -> Result<()> {
    ledger.write(WriteClass::Control, |home| {
        home.db.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<600)
                INSERT INTO released_objects SELECT printf('%064d',i),0 FROM n;
             INSERT INTO objects SELECT digest,1 FROM released_objects;",
        )?;
        Ok(())
    })
}

fn released(home: &impl LedgerReads) -> Result<i64> {
    let sql = "SELECT count(*) FROM released_objects";
    Ok(home.db().query_row(sql, [], |row| row.get(0))?)
}

#[test]
fn pruning_lets_a_command_pass_and_stops_for_a_backup() -> Result<()> {
    let dir = tempdir()?;
    let ledger = Ledger::start(HomeWriter::open(dir.path(), 10, 2, Startup::Live, EMPTY)?);
    expired_releases(&ledger)?;
    // Over the WAL cap while a backup pins it.
    let mut backup = ledger.backup()?;
    let tx = backup.db.transaction()?;
    let before: i64 = tx.query_row("SELECT count(*) FROM objects", [], |r| r.get(0))?;
    ledger.write(WriteClass::Command, |home| {
        home.replay_journal(RecoveryEvidence {
            deleted: &["x"],
            revoked: &[],
        })
    })?;
    assert!(ledger.checkpoints().status().background_writes_paused);
    assert_eq!(ledger.prune()?, Pruned::default());
    assert_eq!((before, ledger.read(released)?), (600, 600));
    drop(tx);
    drop(backup);
    ledger.checkpoint()?;

    // The first step of a prune waits, and a command comes after it.
    let (release, holding) = hold(&ledger)?;
    let pruning = {
        let ledger = ledger.clone();
        thread::spawn(move || ledger.prune())
    };
    while ledger.waiting() == 0 {
        thread::sleep(Duration::from_millis(1));
    }
    let seen = {
        let ledger = ledger.clone();
        thread::spawn(move || ledger.write(WriteClass::Command, |home| released(home)))
    };
    while ledger.waiting() < 2 {
        thread::sleep(Duration::from_millis(1));
    }
    drop(release);
    holding.join().unwrap()?;
    assert_eq!(seen.join().unwrap()?, 600, "ahead of every step");
    pruning.join().unwrap()?;
    assert_eq!(ledger.read(released)?, 0);
    Ok(())
}

#[tokio::test]
async fn a_stream_is_stored_while_a_backup_stops_background_work() -> Result<()> {
    let dir = tempdir()?;
    let ledger = Ledger::start(HomeWriter::open(dir.path(), 10, 2, Startup::Live, EMPTY)?);
    ledger.install_core::<Rows>()?;
    let mut backup = ledger.backup()?;
    let tx = backup.db.transaction()?;
    tx.query_row("SELECT count(*) FROM core_rows_log", [], |_| Ok(()))?;
    ledger.write(WriteClass::Control, |home| insert(home, b"a"))?;
    assert!(ledger.checkpoints().status().background_writes_paused);
    let refused = ledger.write(BACKGROUND, |home| insert(home, b"-"));
    assert!(refused.unwrap_err().is::<BackgroundWritesPaused>());

    // The caller stages a large row. Until the commit only its handle keeps
    // the file, however old that is.
    let object = ledger.cas().stage(b"large")?;
    let digest = object.digest().to_owned();
    let path = dir.path().join("objects").join(&digest);
    age(&path, 30)?;
    drop(tx);
    drop(backup);
    assert_eq!(ledger.collect_orphans()?, 0);
    let mut backup = ledger.backup()?;
    let tx = backup.db.transaction()?;
    tx.query_row("SELECT count(*) FROM core_rows_log", [], |_| Ok(()))?;
    assert!(ledger.checkpoints().status().background_writes_paused);
    let stream = WriteClass::Stream { bytes: 100 };
    ledger
        .core::<Rows, _>(stream, move |tx| {
            tx.execute("INSERT INTO core_rows_log(body) VALUES(x'62')", [])?;
            tx.hold("row/2", object)
        })
        .await?;
    // Durable once it returns, and seen by every new reader.
    assert_eq!(bodies(&ledger)?, "ab");
    drop(tx);
    drop(backup);
    age(&path, 30)?;
    assert_eq!(ledger.collect_orphans()?, 0, "now the row keeps it");
    Ok(())
}

/// What `stalled_for` says once the writer has done what it has.
fn quiet(ledger: &Ledger) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < until {
        if ledger.stalled_for().is_zero() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

#[test]
fn a_writer_that_does_not_commit_is_seen_without_asking_it() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    ledger.write(WriteClass::Control, |home| insert(home, b"a"))?;
    assert!(quiet(&ledger), "an idle writer owes nothing");

    // One job hangs. Nothing waits behind it, and nobody gets an answer.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let other = ledger.clone();
    let hangs = std::thread::spawn(move || {
        other.write(WriteClass::Control, move |home| {
            wait.recv().ok();
            insert(home, b"b")
        })
    });
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while ledger.stalled_for() < Duration::from_millis(60) {
        assert!(std::time::Instant::now() < until, "nobody saw it");
        std::thread::sleep(Duration::from_millis(5));
    }
    go.send(())?;
    hangs.join().unwrap()?;
    assert!(quiet(&ledger));
    Ok(())
}

#[test]
fn commits_that_all_fail_are_a_stall_and_the_first_good_one_ends_it() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    // As a full disk does it: the whole transaction is gone.
    let fail = || {
        let lost = ledger.write(WriteClass::Control, |home| {
            home.db.execute_batch("ROLLBACK")?;
            Ok(())
        });
        assert!(lost.is_err());
    };
    fail();
    std::thread::sleep(Duration::from_millis(40));
    fail();
    std::thread::sleep(Duration::from_millis(5));
    // The writer is idle now, and still nothing could be stored for that long.
    assert!(ledger.stalled_for() >= Duration::from_millis(40));
    ledger.write(WriteClass::Control, |home| insert(home, b"a"))?;
    assert!(quiet(&ledger));
    assert_eq!(bodies(&ledger)?, "a");
    Ok(())
}

#[tokio::test]
async fn a_write_that_must_not_wait_is_alone_or_refused() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    let ran = Arc::new(AtomicUsize::new(0));
    let now = |body: &'static str| {
        let ran = ran.clone();
        ledger.core_now::<Rows, _>(move |tx| {
            ran.fetch_add(1, Ordering::SeqCst);
            tx.execute(
                "INSERT INTO core_rows_log(body) VALUES(?)",
                [body.as_bytes()],
            )?;
            anyhow::ensure!(body != "refused", "refused");
            Ok(body)
        })
    };
    // The writer can still be busy with the end of the write before.
    let idle = async |body| {
        loop {
            match now(body).await {
                Err(error) if error.is::<LedgerBusy>() => tokio::task::yield_now().await,
                result => return result,
            }
        }
    };
    assert_eq!(idle("a").await?, "a");
    assert_eq!(bodies(&ledger)?, "a", "durable once it returns");
    assert_eq!(idle("refused").await.unwrap_err().to_string(), "refused");
    assert_eq!(bodies(&ledger)?, "a");

    // The writer works, and nothing waits.
    let (release, holding) = hold(&ledger)?;
    assert_eq!(ledger.waiting(), 0);
    assert!(now("-").await.unwrap_err().is::<LedgerBusy>());
    drop(release);
    holding.join().unwrap()?;
    assert_eq!(ran.load(Ordering::SeqCst), 2, "a refused one never ran");
    assert_eq!(bodies(&ledger)?, "a");
    Ok(())
}

#[tokio::test]
async fn a_write_that_must_not_wait_is_seen_when_it_hangs() -> Result<()> {
    let dir = tempdir()?;
    let ledger = ledger(dir.path())?;
    assert!(quiet(&ledger));
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let hangs = {
        let ledger = ledger.clone();
        tokio::spawn(async move {
            ledger
                .core_now::<Rows, _>(move |_| Ok(wait.recv().ok()))
                .await
        })
    };
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while ledger.stalled_for() < Duration::from_millis(60) {
        assert!(std::time::Instant::now() < until, "nobody saw it");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    go.send(())?;
    hangs.await??;
    assert!(quiet(&ledger));
    Ok(())
}
