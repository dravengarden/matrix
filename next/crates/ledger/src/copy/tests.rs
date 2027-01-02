//! What no type can say: order, gaps, repeats, restarts and two copies at once.
use super::*;
use crate::Journal;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Small and repeatable. https://prng.di.unimi.it/splitmix64.c
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % sides
    }
}

struct Node {
    dir: PathBuf,
    copy: Option<Copy>,
    /// On the line, and not there yet.
    late: Vec<Increment>,
}

impl Node {
    fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir(&dir)?;
        Ok(Self {
            dir,
            copy: None,
            late: Vec::new(),
        })
    }

    /// As a node does when it cannot go on from where it stands.
    fn compare(&mut self, feed: &Feed, dice: &mut Dice) -> Result<()> {
        let groups = self.copy.as_ref().map(Copy::groups).unwrap_or_default();
        let compared = feed.compare(&groups)?;
        let mut stage = Stage::open(&self.dir)?;
        let mut wanted = stage.missing(self.copy.as_ref(), &compared);
        let mut from = compared.at;
        loop {
            for some in wanted.chunks(50) {
                stage.add(&feed.parts(some)?)?;
                if dice.roll(40) == 0 {
                    // Cut in the middle. The next one finds what is here.
                    return Ok(());
                }
            }
            match feed.after(from, true)? {
                Answer::Many { at, pages } => (from, wanted) = (at, pages),
                Answer::All(last) => return self.end(stage, &last),
                Answer::Nothing => {
                    let parts = feed.parts(&[])?;
                    if parts.at == from {
                        return self.end(stage, &parts.pages);
                    }
                }
                Answer::Unknown => return Ok(()),
            }
        }
    }

    fn end(&mut self, stage: Stage, last: &Increment) -> Result<()> {
        if let Some(copy) = &self.copy {
            return copy.finish(stage, last);
        }
        stage.first(last)?;
        self.copy = Copy::open(&self.dir)?;
        Ok(())
    }

    fn step(&mut self, feed: &Feed, dice: &mut Dice) -> Result<()> {
        let Some(copy) = &self.copy else {
            return self.compare(feed, dice);
        };
        // What was late, in any order, and some of it twice.
        while !self.late.is_empty() && dice.roll(3) > 0 {
            let one = dice.roll(self.late.len() as u64) as usize;
            let old = copy.at();
            let done = copy.apply(&self.late[one])?;
            ensure!((done == Applied::Now) == (copy.at() > old), "position");
            if dice.roll(3) > 0 {
                self.late.swap_remove(one);
            }
        }
        match feed.after(copy.at(), false)? {
            Answer::All(new) => match dice.roll(5) {
                0 => {} // lost
                1 => self.late.push(Increment::parse(&new.bytes())?),
                _ => {
                    let done = copy.apply(&Increment::parse(&new.bytes())?)?;
                    ensure!(done == Applied::Now, "{done:?}");
                }
            },
            Answer::Nothing => {}
            Answer::Many { .. } | Answer::Unknown => self.compare(feed, dice)?,
        }
        if dice.roll(30) == 0 {
            self.copy = Copy::open(&self.dir)?;
        }
        Ok(())
    }

    fn same(&mut self, feed: &Feed, main: &Journal, dice: &mut Dice) -> Result<()> {
        self.late.clear();
        for _ in 0..200 {
            let copy = self.copy.as_ref();
            if let Some(copy) = copy
                && copy.at() > 0
                && matches!(feed.after(copy.at(), false)?, Answer::Nothing)
            {
                // Both read with SQL, as the service does.
                let file = rusqlite::Connection::open(self.dir.join("ledger.sqlite"))?;
                let checked: String = file.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
                ensure!(checked == "ok", "{checked}");
                return ensure_same(&all(main)?, &all(&copy.journal())?);
            }
            self.step(feed, dice)?;
        }
        anyhow::bail!("never equal")
    }
}

fn ensure_same(a: &[(i64, Vec<u8>)], b: &[(i64, Vec<u8>)]) -> Result<()> {
    ensure!(a == b, "{} and {} rows differ", a.len(), b.len());
    Ok(())
}

fn all(db: &Journal) -> Result<Vec<(i64, Vec<u8>)>> {
    db.read_with(|tx| {
        Ok(tx
            .prepare("SELECT id,CAST(body AS BLOB) FROM things ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    })
}

fn change(db: &Journal, dice: &mut Dice) -> Result<()> {
    let (kind, id) = (dice.roll(12), dice.roll(4000) as i64);
    let size = [20, 300, 5000, 60_000][dice.roll(4) as usize];
    let many = if dice.roll(25) == 0 {
        400
    } else {
        1 + dice.roll(4) as i64
    };
    let write = |tx: &rusqlite::Transaction<'_>| {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS things(id INTEGER PRIMARY KEY,body BLOB,word TEXT UNIQUE)",
        )?;
        match kind {
            0..=5 => {
                let mut put = tx.prepare(
                    "INSERT OR REPLACE INTO things VALUES(?,randomblob(?),hex(randomblob(9)))",
                )?;
                for n in 0..many {
                    put.execute((id + n, size))?;
                }
            }
            6..=8 => {
                tx.execute(
                    "UPDATE things SET body=body||'x' WHERE id BETWEEN ? AND ?",
                    (id, id + many),
                )?;
            }
            9 | 10 => {
                tx.execute(
                    "DELETE FROM things WHERE id BETWEEN ? AND ?",
                    (id, id + many * 2),
                )?;
            }
            _ => tx.execute_batch("CREATE INDEX IF NOT EXISTS sizes ON things(length(body))")?,
        }
        Ok(())
    };
    if dice.roll(4) == 0 {
        db.secure_write_with(write)
    } else {
        db.write_with(write)
    }
}

fn history(seed: u64, root: &Path) -> Result<()> {
    let mut dice = Dice(seed);
    let at = root.join("main");
    let stamp = root.join("stamp");
    let mut db = Some(Journal::create(&at, &stamp)?);
    let main = |db: &Option<Journal>| db.clone().context("open");
    let mut feed = main(&db)?.feed()?;
    let mut nodes = [Node::new(root.join("one"))?, Node::new(root.join("two"))?];
    change(&main(&db)?, &mut dice)?;
    for _ in 0..120 {
        for _ in 0..dice.roll(6) {
            change(&main(&db)?, &mut dice)?;
        }
        // The second one is away for most of the time.
        let who = usize::from(dice.roll(6) == 0);
        nodes[who].step(&feed, &mut dice)?;
        if dice.roll(40) == 0 {
            drop((feed, db.take()));
            db = Some(Journal::open(&at, &stamp).context("open again")?);
            feed = main(&db)?.feed()?;
        }
    }
    for node in &mut nodes {
        node.same(&feed, &main(&db)?, &mut dice)?;
    }
    Ok(())
}

#[test]
fn two_copies_become_equal_whatever_the_line_does() -> Result<()> {
    let many = std::env::var("COPY_HISTORIES").map_or(1, |n| n.parse().expect("number"));
    let first = std::env::var("COPY_SEED").map_or(1, |n| n.parse().expect("number"));
    for seed in first..first + many {
        let tmp = tempfile::tempdir()?;
        history(seed, tmp.path()).with_context(|| format!("COPY_SEED={seed}"))?;
    }
    Ok(())
}

/// A copy beside a writer that never stops: each increment is one whole commit,
/// and a reader of the copy never sees half of one.
#[test]
fn a_reader_of_the_copy_sees_whole_commits_only() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = Journal::create(&tmp.path().join("main"), &tmp.path().join("stamp"))?;
    let put = |n: i64| {
        db.write_with(|tx| {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS things(id INTEGER PRIMARY KEY,body BLOB)",
            )?;
            for id in 0..40 {
                tx.execute(
                    "INSERT OR REPLACE INTO things VALUES(?,CAST(? AS BLOB)||zeroblob(900))",
                    (id, n),
                )?;
            }
            Ok(())
        })
    };
    put(0)?;
    let feed = db.feed()?;
    let mut node = Node::new(tmp.path().join("copy"))?;
    while node.copy.is_none() {
        node.compare(&feed, &mut Dice(7))?;
    }
    let copy = node.copy.as_ref().context("copy")?;
    let reads = copy.journal();
    let stop = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let writer = threads.spawn(|| (1..1500).try_for_each(put));
        let reader = threads.spawn(|| -> Result<u64> {
            let mut seen = 0;
            while !stop.load(Ordering::Relaxed) {
                let rows = all(&reads)?;
                ensure!(
                    rows.len() == 40 && rows.iter().all(|r| r.1 == rows[0].1),
                    "half a commit"
                );
                seen += 1;
            }
            Ok(seen)
        });
        let result = (|| -> Result<()> {
            loop {
                let done = writer.is_finished();
                match feed.after(copy.at(), false)? {
                    Answer::All(new) => ensure!(copy.apply(&new)? == Applied::Now),
                    Answer::Nothing if done => return Ok(()),
                    Answer::Nothing => {
                        feed.wait(copy.at(), Duration::from_millis(20));
                    }
                    other => anyhow::bail!("{other:?}"),
                }
            }
        })();
        stop.store(true, Ordering::Relaxed);
        result?;
        ensure!(reader.join().expect("reader")? > 0);
        writer.join().expect("writer")
    })?;
    ensure_same(&all(&db)?, &all(&reads)?)?;
    assert!(
        reads.write_with(|_| Ok(())).is_err(),
        "a copy has no writer"
    );
    Ok(())
}

/// SQLite shows a commit to others before it calls the hook that counts it. Its
/// writer may be held up in between for as long as it takes to move all of the
/// log, and the next commit then begins the log anew.
#[test]
fn a_commit_that_is_moved_before_it_is_counted_is_not_lost() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("ledger.sqlite");
    let open = || rusqlite::Connection::open(&path);
    let (mut db, mover, pin) = (open()?, open()?, crate::upkeep::Pin(open()?));
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")?;
    let frames = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let length = frames.clone();
    db.wal_hook(Some(move |_: &mut rusqlite::hooks::Wal, pages| {
        length.store(pages, Ordering::Relaxed);
        Ok(())
    }))?;
    let commits = trail::Commits::default();
    let count = || {
        commits.one();
        commits.landed(&[], frames.load(Ordering::Relaxed));
    };
    let fold = || {
        pin.hold(&commits, || {
            crate::upkeep::checkpoint(&mover, "PASSIVE").expect("checkpoint")
        })
    };
    db.execute_batch("CREATE TABLE a(n);")?;
    count();
    db.execute_batch("CREATE TABLE b(n);")?;
    count();
    let log = crate::upkeep::log_file(&path);
    assert_eq!(commits.follow(log.clone())?, Some(2));
    // Twice: in the log that was followed first, and in one that began since.
    for round in 0..2 {
        db.execute("INSERT INTO a VALUES(1)", [])?;
        let (_, length, moved) = fold();
        assert_eq!(length, moved, "all of it was moved");
        count();
        let before = std::fs::read(&log)?[16..24].to_vec();
        db.execute("INSERT INTO b VALUES(1)", [])?;
        count();
        assert_ne!(before, std::fs::read(&log)?[16..24], "the log began anew");
        let first = 3 + 2 * round;
        let wrote: Vec<_> = commits.wrote().context("lost")?.into_iter().collect();
        assert_eq!(wrote, [(2, (first, first)), (3, (first + 1, first + 1))]);
    }
    Ok(())
}

/// The main came back from an earlier, smaller copy of itself. Nothing of that
/// is written over the copy, which is made anew.
#[test]
fn a_smaller_ledger_is_another_one() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let made = |name: &str, rows: i64| -> Result<Journal> {
        let db = Journal::create(&root.join(name), &root.join(format!("{name}-stamp")))?;
        db.write_with(|tx| {
            tx.execute_batch("CREATE TABLE things(id INTEGER PRIMARY KEY,body BLOB)")?;
            for id in 0..rows {
                tx.execute("INSERT INTO things VALUES(?,randomblob(3000))", [id])?;
            }
            Ok(())
        })?;
        Ok(db)
    };
    let (large, small) = (made("large", 100)?, made("small", 50)?);
    let (before, after) = (large.feed()?, small.feed()?);
    let mut node = Node::new(root.join("copy"))?;
    // The dice end a comparison now and then, as a cut does.
    let mut dice = Dice(7);
    while node.copy.is_none() {
        node.compare(&before, &mut dice)?;
    }
    let refused = loop {
        if let Err(e) = node.compare(&after, &mut dice) {
            break e;
        }
    };
    assert!(lost(&refused), "{refused}");
    node.copy = None;
    Copy::forget(&node.dir)?;
    node.same(&after, &small, &mut dice)
}

/// A change of the tables spans many pages, and is whole on the copy only at its
/// end.
#[test]
fn other_tables_arrive_as_any_change() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = Journal::create(&tmp.path().join("main"), &tmp.path().join("stamp"))?;
    let tables = |from: u32, to: u32| -> String {
        (from..to)
            .map(|n| format!("CREATE TABLE t{n}(a TEXT UNIQUE, b TEXT UNIQUE) STRICT;"))
            .collect()
    };
    db.write_with(|tx| {
        tx.execute_batch("CREATE TABLE things(id INTEGER PRIMARY KEY,body BLOB)")?;
        Ok(tx.execute_batch(&tables(0, 300))?)
    })?;
    let feed = db.feed()?;
    let mut node = Node::new(tmp.path().join("copy"))?;
    while node.copy.is_none() {
        node.compare(&feed, &mut Dice(7))?;
    }
    let copy = node.copy.as_ref().context("copy")?;
    for turn in 1..6 {
        db.write_with(|tx| Ok(tx.execute_batch(&tables(300 * turn, 300 * turn + 60))?))?;
        let Answer::All(new) = feed.after(copy.at(), false)? else {
            anyhow::bail!("no increment");
        };
        ensure!(copy.apply(&new)? == Applied::Now);
        ensure_same(&all(&db)?, &all(&copy.journal())?)?;
    }
    Ok(())
}
