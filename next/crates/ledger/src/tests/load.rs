//! Everything long at once, and the small commands beside it. Part of the
//! normal gate. It looks for waits that the code causes, so it runs in memory
//! where it can: a builder's disk can take 100 ms for a single sync.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SESSIONS: i64 = 50;
const ROUNDS: usize = 300;

fn seed(db: &Journal) {
    db.write_with(|tx| {
        tx.execute_batch(
            "CREATE TABLE frames(id INTEGER PRIMARY KEY, session INTEGER, body BLOB);
             CREATE INDEX frames_session ON frames(session,id);
             CREATE TABLE commands(id INTEGER PRIMARY KEY, body BLOB);",
        )?;
        let mut add = tx.prepare("INSERT INTO frames(session,body) VALUES(?,randomblob(4000))")?;
        for n in 0..SESSIONS * 50 {
            add.execute([n % SESSIONS])?;
        }
        Ok(())
    })
    .unwrap();
}

struct Waits(Vec<Duration>);

impl Waits {
    fn part(&mut self, of: usize) -> Duration {
        self.0.sort();
        self.0[(self.0.len() * of / 100).min(self.0.len() - 1)]
    }
}

/// How long the commands waited for the ledger while all of it ran.
fn round(db: &Journal, copies: &Path) -> Waits {
    let stop = AtomicBool::new(false);
    let (copied, erased, read) = (
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    let (stop, copied, erased, read) = (&stop, &copied, &erased, &read);
    std::thread::scope(|all| {
        let go = move || !stop.load(Ordering::Relaxed);
        all.spawn(move || {
            while go() {
                if let Ok(file) = db.backup_zstd_while(copies, go) {
                    fs::remove_file(file).unwrap();
                    copied.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        all.spawn(move || {
            for session in 0.. {
                if !go() {
                    break;
                }
                db.erase_with(&[], |tx, _| {
                    Ok(tx.execute("DELETE FROM frames WHERE session=?", [session % SESSIONS])?)
                })
                .unwrap();
                db.write_with(|tx| {
                    Ok(tx.execute(
                        "WITH n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50)
                         INSERT INTO frames(session,body) SELECT ?,randomblob(4000) FROM n",
                        [session % SESSIONS],
                    )?)
                })
                .unwrap();
                erased.fetch_add(1, Ordering::Relaxed);
            }
        });
        for _ in 0..3 {
            all.spawn(move || {
                // A search, a report or a tool: all of the ledger in one read.
                while go() {
                    let sum: i64 = db
                        .read_with(|tx| {
                            Ok(tx.query_row(
                                "SELECT sum(length(hex(body))) FROM frames",
                                [],
                                |r| r.get(0),
                            )?)
                        })
                        .unwrap();
                    assert!(sum > 0);
                    read.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let mut waits = Waits(Vec::new());
        let begun = Instant::now();
        while waits.0.len() < ROUNDS
            || copied.load(Ordering::Relaxed) < 1
            || erased.load(Ordering::Relaxed) < 5
            || read.load(Ordering::Relaxed) < 3
        {
            assert!(
                begun.elapsed() < Duration::from_secs(300),
                "something stands still"
            );
            let before = crate::spent().0;
            let id = db
                .write_with(|tx| {
                    tx.execute("INSERT INTO commands(body) VALUES(randomblob(300))", [])?;
                    Ok(tx.last_insert_rowid())
                })
                .unwrap();
            let found = db
                .read_with(|tx| {
                    Ok(tx
                        .prepare("SELECT 1 FROM commands WHERE id=?")?
                        .exists([id])?)
                })
                .unwrap();
            assert!(found, "its own write");
            waits.0.push(crate::spent().0 - before);
            std::thread::sleep(Duration::from_millis(3));
        }
        stop.store(true, Ordering::Relaxed);
        waits
    })
}

#[test]
fn small_commands_keep_their_limit_while_everything_long_runs() {
    let memory = Path::new("/dev/shm");
    let dir = if memory.is_dir() {
        tempfile::tempdir_in(memory).unwrap()
    } else {
        tempdir().unwrap()
    };
    let path = dir.path().join("ledger");
    let db = Journal::create(&path, &witness(&path)).unwrap();
    let copies = dir.path().join("copies");
    fs::create_dir(&copies).unwrap();
    seed(&db);
    // A loaded builder can stop any thread for a while. What blocks by design
    // is over the limit in every round.
    let mut told = Vec::new();
    for _ in 0..3 {
        let mut waits = round(&db, &copies);
        let (half, most, worst) = (waits.part(50), waits.part(99), waits.part(100));
        told.push(format!("p50 {half:?} p99 {most:?} max {worst:?}"));
        if most <= Duration::from_millis(20) && worst <= crate::LIMIT {
            eprintln!("{}; {:?}", told.join("; "), db.strain());
            return;
        }
    }
    panic!("{}; {:?}", told.join("; "), db.strain());
}
