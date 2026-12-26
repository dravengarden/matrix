//! A small domain with rows of sessions, as an example: it moves, a purge of a session goes
//! through on both sides, and after a restore a person chooses. The marked parts are what a
//! domain writes.
use std::path::Path;

use rusqlite::params;
use serde_json::{Value, json};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    session_rows::{self, SessionTables},
    store::{
        fixtures::session, preferences::faults::failing_at,
        session_lineage::purge_list::SessionRows,
    },
};

// ---- What a domain writes ----

pub(in crate::store) struct ModelTables;

impl CoreTables for ModelTables {
    const NAME: &'static str = "model";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_model_tickets(
            session_id TEXT PRIMARY KEY,
            used INTEGER NOT NULL,
            running INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE core_model_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

/// Session, used, running. A used ticket never becomes unused.
type Ticket = (String, bool, bool);

impl Domain for ModelTables {
    // It has no format of its own, because no host ever moves it.
    const FORMAT: u32 = ledger_format::CATALOG_MOVE;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &["model_tickets"];
    const WITH_SESSION: bool = true;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = Vec<Ticket>;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.model
    }

    async fn read_main(store: &Store) -> Result<Vec<Ticket>> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let rows = "SELECT session_id,used,running FROM model_tickets ORDER BY session_id";
        Ok(sql::query_as(rows).fetch_all(&db.pool).await?)
    }

    fn read(db: &Connection) -> Result<Vec<Ticket>> {
        let rows = "SELECT session_id,used,running FROM core_model_tickets ORDER BY session_id";
        let mut rows = db.prepare(rows)?;
        let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Vec<Ticket>, at_ms: i64) -> Result<()> {
        for (session, used, running) in rows {
            let row = params![session, used, running];
            tx.execute("INSERT INTO core_model_tickets VALUES(?,?,?)", row)?;
        }
        let moved = "INSERT INTO core_model_moved(singleton,at_ms) VALUES(1,?)";
        tx.execute(moved, [at_ms])?;
        Ok(())
    }
}

impl Settle for ModelTables {
    type With = ();

    const AFTER: &'static str = "A ticket that either side knows as used stays used.";

    fn join(mut kept: Vec<Ticket>, other: Option<&Vec<Ticket>>, (): &()) -> Result<Vec<Ticket>> {
        let other = other.map_or(&[][..], Vec::as_slice);
        ensure!(
            !kept.iter().chain(other).any(|(.., running)| *running),
            "a ticket is in use, so nobody can choose yet"
        );
        for (session, used, _) in &mut kept {
            *used |= other.iter().any(|(id, used, _)| id == session && *used);
        }
        Ok(kept)
    }

    fn facts(rows: &Vec<Ticket>) -> Value {
        json!(rows)
    }

    fn loses(joined: &Vec<Ticket>, sides: &[&Vec<Ticket>]) -> Value {
        let gone = sides.iter().flat_map(|side| side.iter());
        let gone = gone.filter(|(id, ..)| joined.iter().all(|(own, ..)| own != id));
        json!({"tickets_of": gone.map(|(id, ..)| id).collect::<Vec<_>>()})
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Vec<Ticket>) -> Result<()> {
        for (session, used, _) in rows {
            let change = "UPDATE model_tickets SET used=$2 WHERE session_id=$1";
            let change = sql::query(change).bind(session).bind(used);
            change.execute(&mut *db).await?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute("DELETE FROM core_model_tickets", [])?;
        tx.execute("DELETE FROM core_model_moved", [])?;
        Ok(())
    }
}

impl SessionRows for ModelTables {
    fn sessions(db: &Connection) -> Result<Vec<String>> {
        let rows = Self::read(db)?.into_iter();
        Ok(rows.map(|(session, ..)| session).collect())
    }

    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        let row = "DELETE FROM core_model_tickets WHERE session_id=?";
        tx.execute(row, [session])?;
        Ok(())
    }
}

impl Store {
    async fn move_model(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        // The rest is refused once the mark is there, and only while it moves this too.
        self.fence_deletions::<ModelTables>(ModelTables::GUARDED)
            .await?;
        self.fence_moved::<ModelTables>(ModelTables::GUARDED, &["INSERT", "UPDATE"])
            .await?;
        const WRITES: &[u32] = &[ModelTables::FORMAT];
        self.move_domain::<ModelTables>(home, ledger, floor, WRITES)
            .await
    }
}

// ---- Tests ----

/// The next process.
async fn start(dir: &Path) -> (Store, Ledger) {
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
        .execute_for_test(
            "CREATE TABLE IF NOT EXISTS model_tickets(
                 session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                 used INTEGER NOT NULL, running INTEGER NOT NULL)",
        )
        .await
        .unwrap();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let located = store.locate_domain::<ModelTables>(Some(home.clone()));
    located.await.unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap();
    let ledger = Ledger::start(writer);
    ledger.install_core::<SessionTables>().unwrap();
    let _ = store.connect_domain::<ModelTables>(&ledger).await;
    (store, ledger)
}

async fn ticket(store: &Store, id: &str) {
    store.insert_session(&session(id)).await.unwrap();
    let row = format!("INSERT INTO model_tickets VALUES('{id}',0,0)");
    store.execute_for_test(&row).await.unwrap();
}

async fn move_out(dir: &Path, store: &Store, ledger: &Ledger) {
    let floor = dir.join("floor");
    let text = json!({"schema": 1, "readerSchema": ModelTables::FORMAT}).to_string();
    std::fs::write(&floor, text).unwrap();
    let home = dir.join("home");
    store.move_model(&home, ledger, &floor).await.unwrap();
}

async fn write(ledger: &Ledger, statement: &'static str) {
    let write = |tx: &CoreTx<'_, ModelTables>| Ok(tx.execute(statement, [])?);
    ledger.core(WriteClass::Control, write).await.unwrap();
}

fn kept(ledger: &Ledger) -> Vec<Ticket> {
    ledger.read(ModelTables::read).unwrap()
}

async fn place(store: &Store) -> DomainPlace {
    store.place_of::<ModelTables>().await
}

fn put(from: &Path, to: &Path) {
    // Another file, so that a connection that is not closed yet cannot touch the copy.
    for more in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", to.display()));
    }
    std::fs::copy(from, to).unwrap();
}

/// A main Store from before the move. Since then `a` was used, which only the ledger
/// knows, and `b` was used in the older main Store.
async fn restored(dir: &Path) {
    let (store, ledger) = start(dir).await;
    ticket(&store, "a").await;
    ticket(&store, "b").await;
    let before = dir.join("before.sqlite");
    let copy = format!("VACUUM INTO '{}'", before.display());
    store.execute_for_test(&copy).await.unwrap();
    move_out(dir, &store, &ledger).await;
    write(
        &ledger,
        "UPDATE core_model_tickets SET used=1 WHERE session_id='a'",
    )
    .await;
    drop((store, ledger));
    // Before it is put back: its file is not open anywhere.
    let db = Connection::open(&before).unwrap();
    let used = "UPDATE model_tickets SET used=1 WHERE session_id='b'";
    db.execute(used, []).unwrap();
    drop(db);
    put(&before, &dir.join("main.sqlite"));
}

async fn doubt(store: &Store) -> Option<Value> {
    store.doubt::<ModelTables>(&()).await.unwrap()
}

async fn settle(store: &Store, keep: Keep) -> Result<Value> {
    let shown = doubt(store).await.context("nothing is in doubt")?;
    let accept = shown["accept"].as_str().unwrap();
    store.settle::<ModelTables>(keep, accept, &()).await?;
    Ok(shown)
}

/// After a choice every start knows the place, no used ticket is unused, and a purge works.
async fn all_is_well(dir: &Path, keep: Keep) {
    let (store, ledger) = start(dir).await;
    assert!(doubt(&store).await.is_none());
    let used = vec![("a".into(), true, false), ("b".into(), true, false)];
    if keep == Keep::Main {
        assert_eq!(place(&store).await, DomainPlace::Main);
        assert_eq!(ModelTables::read_main(&store).await.unwrap(), used);
        assert!(!ledger.read(has::<ModelTables>).unwrap());
    } else {
        assert_eq!(place(&store).await, DomainPlace::Home);
        assert_eq!(kept(&ledger), used);
    }
    let refused = store.execute_for_test("UPDATE model_tickets SET used=0");
    assert_eq!(refused.await.is_err(), keep == Keep::Home);
    store.delete_session("a").await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    store.forget_purged_session_rows().await.unwrap();
    assert!(!kept(&ledger).iter().any(|(id, ..)| id == "a"));
}

#[tokio::test]
async fn a_person_chooses_a_side_and_the_choice_is_noted() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored(dir).await;
        let (store, ledger) = start(dir).await;
        assert_eq!(place(&store).await, DomainPlace::Lost);
        assert!(store.stay::<ModelTables>().await.is_err());
        let blind = store.settle::<ModelTables>(keep, "blind", &()).await;
        assert!(blind.is_err());
        assert!(store.last_choice::<ModelTables>().await.unwrap().is_none());

        let shown = settle(&store, keep).await.unwrap();
        let choice = store.last_choice::<ModelTables>().await.unwrap().unwrap();
        assert_eq!(choice["keep"], json!(keep));
        assert_eq!(choice["accept"], shown["accept"]);
        assert!(!choice["generation"].as_str().unwrap().is_empty());
        // Nothing is left to choose.
        assert!(settle(&store, keep).await.is_err());
        drop((store, ledger));
        all_is_well(dir, keep).await;
    }
}

#[tokio::test]
async fn nobody_chooses_while_something_runs() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored(dir).await;
    let (store, ledger) = start(dir).await;
    write(
        &ledger,
        "UPDATE core_model_tickets SET running=1 WHERE session_id='a'",
    )
    .await;
    let before = (doubt(&store).await, kept(&ledger));
    for keep in [Keep::Main, Keep::Home] {
        assert!(settle(&store, keep).await.is_err());
    }
    assert_eq!((doubt(&store).await, kept(&ledger)), before);
    write(&ledger, "UPDATE core_model_tickets SET running=0").await;
    settle(&store, Keep::Home).await.unwrap();
    drop((store, ledger));
    all_is_well(dir, Keep::Home).await;
}

#[tokio::test]
async fn a_choice_that_breaks_off_is_made_again() {
    for (keep, point) in [
        (Keep::Main, "after the choice is noted"),
        (Keep::Main, "before the settled rows"),
        (Keep::Main, "after the settled rows"),
        (Keep::Main, "after the ledger commit"),
        (Keep::Home, "after the choice is noted"),
        (Keep::Home, "after the ledger commit"),
        (Keep::Home, "between the found mark and its guards"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored(dir).await;
        let (store, ledger) = start(dir).await;
        let broken = failing_at(point, settle(&store, keep)).await;
        assert!(broken.is_err(), "{point}");
        assert!(store.stay::<ModelTables>().await.is_err(), "{point}");
        drop((store, ledger));
        let (store, ledger) = start(dir).await;
        assert_eq!(place(&store).await, DomainPlace::Lost, "{point}");
        let shown = settle(&store, keep).await.unwrap();
        assert_eq!(shown["last_choice"]["keep"], json!(keep), "{point}");
        drop((store, ledger));
        all_is_well(dir, keep).await;
    }
}

/// The main Store commits its part of a purge first. Whatever ends the process then, the
/// next pass removes the rest.
#[tokio::test]
async fn a_purge_goes_through_after_the_move() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    for id in ["a", "b", "c"] {
        ticket(&store, id).await;
    }
    store
        .fence_deletions::<ModelTables>(ModelTables::GUARDED)
        .await
        .unwrap();
    store
        .set_moved_mark::<ModelTables>(Some(MOVING))
        .await
        .unwrap();
    store.delete_session("a").await.unwrap();
    // While both stores have the rows, the purge waits.
    let _ = store.purge_deleted(-1).await;
    assert_eq!(ModelTables::read_main(&store).await.unwrap().len(), 3);
    store.set_moved_mark::<ModelTables>(None).await.unwrap();
    move_out(dir, &store, &ledger).await;

    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert_eq!(kept(&ledger).len(), 3);
    drop((store, ledger));
    let (store, ledger) = start(dir).await;
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 1);
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    let left = kept(&ledger);
    let left: Vec<_> = left.iter().map(|(id, ..)| id.as_str()).collect();
    assert_eq!(left, ["b", "c"]);

    // In the commit that decides, for a session that its actor has.
    let decide = |tx: &CoreTx<'_, SessionTables>| {
        crate::store::session_lineage::purge_list::forget(tx, "b")?;
        anyhow::bail!("not decided")
    };
    let decided: Result<()> = ledger.core(WriteClass::Control, decide).await;
    assert!(decided.is_err());
    assert_eq!(kept(&ledger).len(), 2);
}

/// A session can be missing because the main Store is an older copy, or purged only in
/// another line of it.
#[tokio::test]
async fn rows_stay_without_a_purge_and_with_an_actor() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    ticket(&store, "a").await;
    move_out(dir, &store, &ledger).await;
    write(
        &ledger,
        "INSERT INTO core_model_tickets VALUES('unknown',0,0),('owned',0,0)",
    )
    .await;
    let take = |tx: &CoreTx<'_, SessionTables>| session_rows::take(tx, "owned");
    ledger.core(WriteClass::Control, take).await.unwrap();
    let note = "INSERT INTO session_purges(session_id,purged_at_ms) VALUES('owned',1)";
    store.execute_for_test(note).await.unwrap();
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    assert_eq!(kept(&ledger).len(), 3);
}
