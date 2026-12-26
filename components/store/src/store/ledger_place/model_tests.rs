//! A small domain with rows of sessions, as an example: it moves, a purge of a session goes
//! through on both sides, and after a restore a person chooses. The marked parts are what a
//! domain writes.
use rusqlite::params;
use serde_json::{Value, json};

use super::{
    choice_tests::{
        Restored, a_choice_always_works, every_table_has_a_fence, move_out, restored, schemas,
        settle, start,
    },
    *,
};
use crate::{
    session_rows::{self, SessionTables},
    store::{
        account_controls::ledger::HoldTables,
        agents::home::rows::CatalogTables,
        fixtures::session,
        machines::ledger::MachineTables,
        managed_calls::ledger::CallTables,
        notices::{ledger::NoticeTables, watches::WatchTables},
        session_lineage::purge_list::{self, SessionRows},
        tasks::TaskTables,
        workflows::ledger::WorkflowTables,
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
            state INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE core_model_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

/// Session, used, state. A used ticket never becomes unused.
type Ticket = (String, bool, i64);

const IDLE: i64 = 0;
/// Its use has begun. Only the process that did so can end it.
const BEGUN: i64 = 1;
/// Nobody knows how its use ended. A person decides, and nothing repeats it.
const UNCERTAIN: i64 = 2;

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
        let rows = "SELECT session_id,used,state FROM model_tickets ORDER BY session_id";
        Ok(sql::query_as(rows).fetch_all(&db.pool).await?)
    }

    fn read(db: &Connection) -> Result<Vec<Ticket>> {
        let rows = "SELECT session_id,used,state FROM core_model_tickets ORDER BY session_id";
        let mut rows = db.prepare(rows)?;
        let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Vec<Ticket>, at_ms: i64) -> Result<()> {
        for (session, used, state) in rows {
            let row = params![session, used, state];
            tx.execute("INSERT INTO core_model_tickets VALUES(?,?,?)", row)?;
        }
        let moved = "INSERT INTO core_model_moved(singleton,at_ms) VALUES(1,?)";
        tx.execute(moved, [at_ms])?;
        Ok(())
    }
}

impl Settle for ModelTables {
    /// Whether a ticket is in use now, in this process or at a Machine.
    type With = bool;

    const AFTER: &'static str = "A ticket that either side knows as used stays used. One \
         whose use has begun is uncertain afterwards.";

    fn join(
        mut kept: Vec<Ticket>,
        other: Option<&Vec<Ticket>>,
        runs: &bool,
    ) -> Result<Vec<Ticket>> {
        ensure!(
            !runs,
            "a ticket is in use; choose again once that has ended"
        );
        let other = other.map_or(&[][..], Vec::as_slice);
        for (session, used, state) in &mut kept {
            *used |= other.iter().any(|(id, used, _)| id == session && *used);
            if *state == BEGUN {
                *state = UNCERTAIN;
            }
        }
        Ok(kept)
    }

    fn facts(rows: &Vec<Ticket>) -> Value {
        json!(rows)
    }

    fn loses(joined: &Vec<Ticket>, sides: &[&Vec<Ticket>]) -> Value {
        let rows = sides.iter().flat_map(|side| side.iter());
        let gone = rows.filter(|row| !joined.contains(row));
        json!({"tickets": gone.collect::<Vec<_>>()})
    }

    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Vec<Ticket>) -> Result<()> {
        for (session, used, state) in rows {
            let change = "UPDATE model_tickets SET used=$2, state=$3 WHERE session_id=$1";
            let change = sql::query(change).bind(session).bind(used).bind(state);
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

// ---- Tests ----

/// The main table of the model, which no migration makes.
async fn tables(store: &Store) -> Result<()> {
    let table = "CREATE TABLE IF NOT EXISTS model_tickets(
        session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
        used INTEGER NOT NULL, state INTEGER NOT NULL)";
    store.execute_for_test(table).await?;
    Ok(())
}

async fn ticket(store: &Store, id: &str, state: i64) -> Result<()> {
    store.insert_session(&session(id)).await?;
    let row = format!("INSERT INTO model_tickets VALUES('{id}',0,{state})");
    store.execute_for_test(&row).await?;
    Ok(())
}

/// The use of `a` has begun in the main Store, and has ended in the ledger.
const RESTORED: Restored<ModelTables> = Restored {
    main: |store| {
        Box::pin(async {
            tables(store).await?;
            ticket(store, "a", BEGUN).await?;
            ticket(store, "b", IDLE).await
        })
    },
    later: |tx| {
        let ended = "UPDATE core_model_tickets SET used=1, state=0 WHERE session_id='a'";
        tx.execute(ended, [])?;
        Ok(())
    },
    also_reads: &[],
    with: || false,
};

#[tokio::test]
async fn a_person_can_always_choose_one_side() {
    a_choice_always_works(&RESTORED).await;
}

/// Every one with a generation, that has no test of its own with `a_choice_always_works`.
#[tokio::test]
async fn no_domain_has_forgotten_a_table() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, _ledger) = start::<ModelTables>(dir).await;
    every_table_has_a_fence::<CatalogTables>(dir, &store, &[]).await;
    every_table_has_a_fence::<HoldTables>(dir, &store, &[]).await;
    every_table_has_a_fence::<crate::store::provider_accounts::home::Tables>(dir, &store, &[])
        .await;
    every_table_has_a_fence::<MachineTables>(dir, &store, &[]).await;
    // Work moves together, so one part can read the tables of another. The owner of a
    // session and how often it was cleared matter only for open work, which does not move.
    let mut work = CallTables::main_tables();
    work.extend(TaskTables::main_tables());
    work.extend(WorkflowTables::main_tables());
    work.extend(WatchTables::main_tables());
    work.extend(NoticeTables::main_tables());
    let mut work: Vec<_> = work.iter().map(|table| &**table).collect();
    work.extend(["sessions", "session_widget_clears"]);
    every_table_has_a_fence::<CallTables>(dir, &store, &work).await;
    every_table_has_a_fence::<TaskTables>(dir, &store, &work).await;
    every_table_has_a_fence::<WorkflowTables>(dir, &store, &work).await;
    every_table_has_a_fence::<WatchTables>(dir, &store, &work).await;
    every_table_has_a_fence::<NoticeTables>(dir, &store, &work).await;
}

/// The fence of another release has the same name and lets something through.
#[tokio::test]
async fn a_domain_does_not_move_with_another_fence() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start::<ModelTables>(dir).await;
    tables(&store).await.unwrap();
    let other = "CREATE TRIGGER model_tickets_moving_delete BEFORE DELETE ON model_tickets \
         WHEN 0 BEGIN SELECT 1; END";
    store.execute_for_test(other).await.unwrap();
    let refused = store.leave::<ModelTables>(&ledger).await.err().unwrap();
    assert!(refused.to_string().contains("another fence"), "{refused}");
    assert!(store.moved_mark::<ModelTables>().await.unwrap().is_none());
    let remove = "DROP TRIGGER model_tickets_moving_delete";
    store.execute_for_test(remove).await.unwrap();
    move_out::<ModelTables>(dir, &store, &ledger).await;
}

async fn is_refused<D: Domain>(dir: &Path, store: &Store, ledger: &Ledger) {
    let before = schemas(dir);
    let (allows, old) = (dir.join("allows"), dir.join("old"));
    let text = json!({"schema": 1, "readerSchema": D::FORMAT}).to_string();
    std::fs::write(&allows, text).unwrap();
    let writes: &'static [u32] = Box::leak(Box::new([D::FORMAT]));
    let home = dir.join("home");
    // This release does not write it, or the host may go back to one that cannot read it.
    for (floor, writes) in [(&allows, &[][..]), (&old, writes)] {
        let moved = store.move_domain::<D>(&home, ledger, floor, writes).await;
        let refused = moved.unwrap_err().to_string();
        assert_eq!(refused, "rollback_release_unverified", "{}", D::NAME);
        assert_eq!(schemas(dir), before, "{}", D::NAME);
    }
}

/// A command that may not move anything leaves nothing behind, no fence and no table.
#[tokio::test]
async fn a_move_that_is_not_allowed_changes_no_schema() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start::<ModelTables>(dir).await;
    tables(&store).await.unwrap();
    is_refused::<ModelTables>(dir, &store, &ledger).await;
    is_refused::<CatalogTables>(dir, &store, &ledger).await;
    is_refused::<HoldTables>(dir, &store, &ledger).await;
    is_refused::<crate::store::provider_accounts::home::Tables>(dir, &store, &ledger).await;
    is_refused::<MachineTables>(dir, &store, &ledger).await;
    // The commands of the operator, in this release and on a host without a floor.
    let before = schemas(dir);
    let (home, floor) = (dir.join("home"), dir.join("old"));
    assert!(store.move_catalog(&home, &ledger, &floor).await.is_err());
    assert!(store.move_holds(&home, &ledger, &floor).await.is_err());
    assert_eq!(schemas(dir), before);
}

/// The others would lose the generation of their move.
#[tokio::test]
async fn a_domain_without_generations_takes_no_other_along() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start::<ModelTables>(dir).await;
    tables(&store).await.unwrap();
    let all = vec![
        store.leave::<ModelTables>(&ledger).await.unwrap().unwrap(),
        store
            .leave::<ReceiptTables>(&ledger)
            .await
            .unwrap()
            .unwrap(),
    ];
    let floor = dir.join("floor");
    let moved = store.move_together(all, dir, &ledger, &floor, &[], None);
    let refused = moved.await.unwrap_err().to_string();
    assert!(refused.contains("generations"), "{refused}");
    assert!(store.moved_mark::<ModelTables>().await.unwrap().is_none());
}

async fn write(ledger: &Ledger, statement: &'static str) {
    let write = |tx: &CoreTx<'_, ModelTables>| Ok(tx.execute(statement, [])?);
    ledger.core(WriteClass::Control, write).await.unwrap();
}

fn kept(ledger: &Ledger) -> Vec<String> {
    let rows = ledger.read(ModelTables::read).unwrap().into_iter();
    rows.map(|(id, ..)| id).collect()
}

/// `accept` covers what a person does not see, and a choice waits for work that goes on.
#[tokio::test]
async fn a_choice_is_refused_after_a_change_and_during_work() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored(dir, &RESTORED).await;
    let (store, ledger) = start::<ModelTables>(dir).await;
    let shown = store.doubt::<ModelTables>(&true).await.unwrap().unwrap();
    assert!(shown["main"]["refused"].is_string() && shown["home"]["refused"].is_string());
    let accept = shown["accept"].as_str().unwrap();
    for keep in [Keep::Main, Keep::Home] {
        let busy = store.settle::<ModelTables>(keep, accept, &true).await;
        assert!(busy.unwrap_err().to_string().contains("in use"));
    }
    write(&ledger, "UPDATE core_model_tickets SET used=1").await;
    for keep in [Keep::Main, Keep::Home] {
        let old = store.settle::<ModelTables>(keep, accept, &false).await;
        assert!(old.unwrap_err().to_string().contains("have changed"));
    }
    assert!(store.last_choice::<ModelTables>().await.unwrap().is_none());
    assert!(!dir.join("home/before-choices").exists());
}

/// The main Store commits its part of a purge first. Whatever ends the process then, the
/// next pass removes the rest.
#[tokio::test]
async fn a_purge_goes_through_after_the_move() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start::<ModelTables>(dir).await;
    ledger.install_core::<SessionTables>().unwrap();
    tables(&store).await.unwrap();
    for id in ["a", "b", "c"] {
        ticket(&store, id, IDLE).await.unwrap();
    }
    store.delete_session("a").await.unwrap();
    store.fence::<ModelTables>().await.unwrap();
    let mark = store.set_moved_mark::<ModelTables>(Some(MOVING));
    mark.await.unwrap();
    // While both stores have the rows, the purge waits.
    let _ = store.purge_deleted(-1).await;
    assert_eq!(ModelTables::read_main(&store).await.unwrap().len(), 3);
    store.set_moved_mark::<ModelTables>(None).await.unwrap();
    move_out::<ModelTables>(dir, &store, &ledger).await;
    let old = store.execute_for_test("UPDATE model_tickets SET used=0");
    assert!(old.await.is_err());

    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert_eq!(kept(&ledger).len(), 3);
    drop((store, ledger));
    let (store, ledger) = start::<ModelTables>(dir).await;
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 1);
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    assert_eq!(kept(&ledger), ["b", "c"]);

    // In the commit that decides, for a session that its actor has.
    for decided in [false, true] {
        let decide = move |tx: &CoreTx<'_, SessionTables>| {
            purge_list::forget(tx, "b")?;
            ensure!(decided, "not decided");
            Ok(())
        };
        let done = ledger.core(WriteClass::Control, decide).await;
        assert_eq!(done.is_ok(), decided);
        assert_eq!(kept(&ledger).contains(&"b".to_owned()), !decided);
    }
}

/// A start that finds the ledger's rows with an older main Store guards the old ones, and
/// the purge of a session still goes through.
#[tokio::test]
async fn a_purge_goes_through_after_a_choice() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored(dir, &RESTORED).await;
        let (store, ledger) = start::<ModelTables>(dir).await;
        ledger.install_core::<SessionTables>().unwrap();
        settle::<ModelTables>(&store, keep, &false).await.unwrap();
        store.delete_session("a").await.unwrap();
        assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
        store.forget_purged_session_rows().await.unwrap();
        assert_eq!(ModelTables::read_main(&store).await.unwrap().len(), 1);
        assert!(!kept(&ledger).contains(&"a".to_owned()));
    }
}

/// A session can be missing because the main Store is an older copy, or purged only in
/// another line of it.
#[tokio::test]
async fn rows_stay_without_a_purge_and_with_an_actor() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start::<ModelTables>(dir).await;
    ledger.install_core::<SessionTables>().unwrap();
    tables(&store).await.unwrap();
    move_out::<ModelTables>(dir, &store, &ledger).await;
    let rows = "INSERT INTO core_model_tickets VALUES('unknown',0,0),('owned',0,0)";
    write(&ledger, rows).await;
    let take = |tx: &CoreTx<'_, SessionTables>| session_rows::take(tx, "owned");
    ledger.core(WriteClass::Control, take).await.unwrap();
    let note = "INSERT INTO session_purges(session_id,purged_at_ms) VALUES('owned',1)";
    store.execute_for_test(note).await.unwrap();
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    assert_eq!(kept(&ledger).len(), 2);
}
