use std::{
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::json;

use super::*;
use crate::{
    actor_ledger::{HomeWriter, LedgerBusy, LedgerReads as _, RecoveryEvidence, Startup},
    digest::hex_sha256,
    ledger_format::LedgerState,
    store::{
        by_session::{Places, model_tests::NoteTables},
        ledger_place::{model_tests::ModelTables, write_copy},
        library::{documents, rows::LibraryTables},
        preferences::faults::KILL_AT,
        session_lineage::worktree_deletions::Evidence,
        session_marks::{Side, births::keyed::Keys},
    },
};

/// It is purged.
const S: &str = "sess-purged";
/// Everything that belongs to it stays.
const OTHER: &str = "sess-other";
const DIR: &str = "MATRIX_TEST_MOVED_PURGE_DIR";
const POINTS: [&str; 4] = [
    "inside the purge commit",
    "after the purge commit",
    "inside the purge of the main Store",
    "after the purge of the main Store",
];
/// Everything that names a session in the main Store.
const MAIN: &str = "SELECT 'session', id FROM sessions \
     UNION ALL SELECT 'purge', session_id FROM session_purges \
     UNION ALL SELECT 'worktree', session_id || ' ' || runtime || ' ' || execution || ' ' \
        || incarnation FROM worktree_deletions \
     UNION ALL SELECT 'native', source_session_id || ' ' || native_conversation_id || ' ' \
        || state FROM native_conversation_purges \
     UNION ALL SELECT 'mark', key FROM settings WHERE key LIKE 'session_ledger:%' ORDER BY 1, 2";
/// The same of the ledger.
const LEDGER: &str = "SELECT 'item', session_id FROM core_session_items \
     UNION ALL SELECT 'owner', session_id FROM core_session_owners \
     UNION ALL SELECT 'command', session_id FROM core_session_commands \
     UNION ALL SELECT 'ticket', session_id FROM core_model_tickets \
     UNION ALL SELECT 'birth key', session_id FROM core_birth_keys \
     UNION ALL SELECT 'binding', session_id FROM core_session_bindings \
     UNION ALL SELECT 'conversation', session_id FROM core_session_natives \
     UNION ALL SELECT 'worker', session_id FROM core_session_workers \
     UNION ALL SELECT 'part', session_id FROM core_session_parts \
     UNION ALL SELECT DISTINCT 'detail', session_id FROM core_session_details \
     UNION ALL SELECT 'completion', session_id FROM core_session_completions \
     UNION ALL SELECT 'actor', actor FROM actors \
        WHERE actor NOT IN (SELECT actor FROM deleted) \
     UNION ALL SELECT 'purge', session_id || ' ' || (rest IS NOT NULL) \
        FROM core_purge_sessions ORDER BY 1, 2";

fn uuid(last: char) -> String {
    format!("00000000-0000-4000-8000-00000000000{last}")
}

/// What the ledger says of the session. The rows of the main Store say something else.
fn rest() -> Rest {
    Rest {
        worktree: Some(Worktree {
            runtime: "host-a".into(),
            execution: "host-a".into(),
            incarnation: crate::UNATTESTED_WEB_WORKTREE.into(),
        }),
        natives: vec![PurgedSessionNativeScope {
            agent_no: 1,
            machine_id: "host-a".into(),
            provider_id: "antigravity".into(),
            account_id: "account".into(),
            session_id: S.into(),
            native_ids: [uuid('1')].into(),
        }],
    }
}

fn state(dir: &Path) -> PathBuf {
    dir.join("home")
}

/// Another process with the same main Store, after its start has looked at the marks.
async fn start(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
        .settle_session_marks(Some(state(dir)), None)
        .await
        .unwrap();
    store.purges_for_test(dir);
    store
}

/// The process ends. Its files may be replaced after that.
async fn stop(store: Store) {
    let StorageBackend::Sqlite(db) = &store.backend else {
        panic!("SQLite")
    };
    db.pool.close().await;
}

/// An earlier handle closes the ledger on its own thread.
async fn ledger(dir: &Path) -> Ledger {
    std::fs::create_dir_all(state(dir)).unwrap();
    for _ in 0..100 {
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        if let Ok(writer) = HomeWriter::open(&state(dir), 10, 1024, Startup::Live, evidence) {
            let ledger = Ledger::start(writer);
            ledger.install_core::<SessionTables>().unwrap();
            ledger.install_core::<PurgeTables>().unwrap();
            ledger.install_core::<ModelTables>().unwrap();
            ledger.install_core::<Keys>().unwrap();
            return ledger;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the ledger is still open");
}

fn rows(db: &Connection, query: &str) -> Vec<String> {
    let mut query = db.prepare(query).unwrap();
    let row = |row: &rusqlite::Row<'_>| {
        Ok(format!(
            "{} {}",
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?
        ))
    };
    let rows = query.query_map([], row).unwrap();
    rows.map(Result::unwrap).collect()
}

fn main_db(dir: &Path) -> Connection {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db
}

fn main_rows(dir: &Path) -> Vec<String> {
    rows(&main_db(dir), MAIN)
}

fn ledger_rows(ledger: &Ledger) -> Vec<String> {
    ledger.read(|db| Ok(rows(db, LEDGER))).unwrap()
}

fn copy_main(dir: &Path, from: &str, to: &str) {
    for end in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.join(format!("main.sqlite{end}")));
    }
    std::fs::copy(dir.join(from), dir.join(to)).unwrap();
}

/// Two sessions with actors. `S` was deleted long ago.
async fn seed(dir: &Path) {
    let store = start(dir).await;
    let ledger = ledger(dir).await;
    // A domain that has moved before.
    let moved = |tx: &CoreTx<'_, ModelTables>| {
        let moved = "INSERT INTO core_model_moved(singleton,at_ms) VALUES(1,1)";
        Ok(tx.execute(moved, [])?)
    };
    ledger.core(WriteClass::Control, moved).await.unwrap();
    for id in [S, OTHER] {
        let mut session = crate::store::fixtures::session(id);
        session.provider = "antigravity".into();
        store.insert_session(&session).await.unwrap();
        // A binding of an earlier time.
        let native = "INSERT INTO session_native_conversations\
             (session_id,native_conversation_id,created_at_ms,agent_no) VALUES($1,$2,1,1)";
        let StorageBackend::Sqlite(db) = &store.backend else {
            panic!("SQLite")
        };
        sql::query(native)
            .bind(id)
            .bind(uuid('9'))
            .execute(&db.pool)
            .await
            .unwrap();
        let import = |_| async {
            ledger
                .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                    session_rows::take(tx, id)?;
                    let actor = format!("session:{id}");
                    tx.execute("INSERT INTO actors VALUES(?,'scope',7,x'')", [actor])?;
                    let body = session_rows::Body::Inline("{}".into());
                    session_rows::put_item(tx, id, "draft", body)?;
                    tx.execute(
                        "INSERT INTO core_session_commands VALUES(?,'message','m','done',1)",
                        [id],
                    )?;
                    let ticket = "INSERT INTO core_model_tickets VALUES(?,0,0)";
                    tx.execute(ticket, [id])?;
                    let key = "INSERT INTO core_birth_keys VALUES(?1,?1,'r','d',1)";
                    tx.execute(key, [id])?;
                    let (native, cwd) =
                        (uuid(if id == S { '1' } else { '2' }), format!("/work/{id}"));
                    let state = fixtures::State {
                        machine: "host-a",
                        cwd: &cwd,
                        source: "/source",
                        native: &native,
                    };
                    fixtures::put(tx, id, &state)?;
                    Ok(())
                })
                .await
        };
        store.move_session(&ledger, id, import).await.unwrap();
    }
    store
        .execute_for_test(&format!(
            "UPDATE sessions SET deleted_at_ms=1, origin='web', cwd='/work/old', \
             workspace_source_path='/source' WHERE id='{S}'"
        ))
        .await
        .unwrap();
    stop(store).await;
}

/// The next sweep tries again when the writer is still busy with something else.
async fn purge(store: &Store, ledger: &Ledger) -> Result<bool> {
    loop {
        let purge = store.purge_moved(ledger, S, 3, |_, _| Ok(7));
        match purge.await {
            Err(error) if error.is::<LedgerBusy>() => tokio::task::yield_now().await,
            result => return result,
        }
    }
}

/// What there is once the purge is over.
fn is_purged(dir: &Path, ledger: &Ledger, case: &str) {
    let native = uuid('1');
    assert_eq!(
        main_rows(dir),
        [
            format!("mark session_ledger:purged:{S}"),
            format!("mark session_ledger:session:{OTHER}"),
            format!("native {S} {native} pending"),
            format!("purge {S}"),
            format!("session {OTHER}"),
            format!(
                "worktree {S} host-a host-a {}",
                crate::UNATTESTED_WEB_WORKTREE
            ),
        ],
        "{case}"
    );
    assert_eq!(
        ledger_rows(ledger),
        [
            format!("actor session:{OTHER}"),
            format!("binding {OTHER}"),
            // It outlives the session, or its creation could be repeated.
            format!("birth key {OTHER}"),
            format!("birth key {S}"),
            format!("command {OTHER}"),
            format!("completion {OTHER}"),
            format!("conversation {OTHER}"),
            format!("detail {OTHER}"),
            format!("item {OTHER}"),
            format!("owner {OTHER}"),
            format!("part {OTHER}"),
            format!("purge {S} 0"),
            format!("ticket {OTHER}"),
            format!("worker {OTHER}"),
        ],
        "{case}"
    );
    assert_eq!(birth_key(ledger, S), ("purged".into(), None, 1), "{case}");
    assert_eq!(birth_key(ledger, OTHER).0, "r", "{case}");
}

/// Request, plan, and whether it is used up.
fn birth_key(ledger: &Ledger, session: &str) -> (String, Option<String>, i64) {
    let query = "SELECT request,decision,committed FROM core_birth_keys WHERE session_id=?";
    let row = |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
    ledger
        .read(|db| Ok(db.query_row(query, [session], row)?))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_purge_records_what_the_ledger_says_and_not_the_old_rows() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    let refuses = |_: &Tx<'_>, _| bail!("a turn runs");
    let before = (main_rows(dir), ledger_rows(&ledger));
    assert!(store.purge_moved(&ledger, S, 3, refuses).await.is_err());
    assert_eq!((main_rows(dir), ledger_rows(&ledger)), before);
    // The actor has had a turn since, or a draft of it is on its way.
    let core = |query: &'static str| {
        let write = move |tx: &Tx<'_>| Ok(tx.execute(query, [S])?);
        ledger.core::<PurgeTables, _>(WriteClass::Control, write)
    };
    for (open, over) in [
        (
            "UPDATE actors SET revision=8 WHERE actor='session:' || ?",
            "UPDATE actors SET revision=7 WHERE actor='session:' || ?",
        ),
        (
            "INSERT INTO core_session_transfers VALUES(?,'t','{}',0)",
            "DELETE FROM core_session_transfers WHERE session_id=?",
        ),
    ] {
        core(open).await.unwrap();
        let before = (main_rows(dir), ledger_rows(&ledger));
        assert!(purge(&store, &ledger).await.is_err(), "{open}");
        assert_eq!((main_rows(dir), ledger_rows(&ledger)), before);
        core(over).await.unwrap();
    }
    // Its time is not over, and the other one was never deleted.
    let long = i64::from(i32::MAX);
    let rest_of = |_: &Tx<'_>, _| -> Result<i64> { panic!("nobody asks for it") };
    assert!(!store.purge_moved(&ledger, S, long, rest_of).await.unwrap());
    assert!(!store.purge_moved(&ledger, OTHER, 3, rest_of).await.unwrap());
    // The purge of the main Store leaves it alone, and so does the clean-up.
    assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
    assert_eq!(
        store.worktree_deletion(S).await.unwrap(),
        Evidence::LiveOrUnsupported
    );
    assert_eq!((main_rows(dir), ledger_rows(&ledger)), before);

    assert!(purge(&store, &ledger).await.unwrap());
    is_purged(dir, &ledger, "at once");
    assert_eq!(
        store.worktree_deletion(S).await.unwrap(),
        Evidence::Deleted {
            runtime: "host-a".into(),
            execution: "host-a".into(),
            incarnation: crate::UNATTESTED_WEB_WORKTREE.into(),
        }
    );
    assert_eq!(store.finish_purges(&ledger).await.unwrap(), 0);
    assert!(!purge(&store, &ledger).await.unwrap());
    is_purged(dir, &ledger, "again");
    stop(store).await;
    let store = start(dir).await;
    let left = store.left_out_sessions().await.unwrap();
    assert_eq!(left.keys().collect::<Vec<_>>(), [OTHER]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let (store, ledger) = (start(&dir).await, ledger(&dir).await);
    // The parent may have killed an earlier one.
    store.finish_purges(&ledger).await.unwrap();
    purge(&store, &ledger).await.unwrap();
}

fn killed_at(dir: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kill_at_any_step_purges_all_of_it_or_nothing() {
    for (step, point) in POINTS.into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        seed(dir).await;
        let before = main_rows(dir);
        killed_at(dir, point);
        if step < 3 {
            assert_eq!(main_rows(dir), before, "{point}");
        }
        let store = start(dir).await;
        let left = store.left_out_sessions().await.unwrap();
        assert!(left.contains_key(S), "{point}: the Hub does not get it");
        // The clean-up may act only once the main Store has its part.
        let evidence = store.worktree_deletion(S).await.unwrap();
        let may = matches!(evidence, Evidence::Deleted { .. });
        assert_eq!(may, step == 3, "{point}");
        assert_eq!(store.purge_deleted(3).await.unwrap(), 0, "{point}");
        let ledger = ledger(dir).await;
        let decided = usize::from(step > 0);
        assert_eq!(store.finish_purges(&ledger).await.unwrap(), decided);
        if step == 0 {
            assert_eq!(main_rows(dir), before);
            assert!(purge(&store, &ledger).await.unwrap());
        }
        is_purged(dir, &ledger, point);
    }
    // The second process dies too, now while it finishes the work of the first.
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    for point in [POINTS[1], POINTS[2], POINTS[3]] {
        killed_at(dir, point);
    }
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    assert_eq!(store.finish_purges(&ledger).await.unwrap(), 1);
    is_purged(dir, &ledger, "after three kills");
}

/// The main Store comes back from a copy that was made at another time than the ledger.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_main_store_gives_nothing_away() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let checkpoint = "PRAGMA wal_checkpoint(TRUNCATE)";
    let save = |name: &str| {
        let db = main_db(dir);
        db.query_row(checkpoint, [], |_| Ok(())).unwrap();
        drop(db);
        copy_main(dir, "main.sqlite", name);
    };
    save("before");
    // An owner took it out of the Trash in this copy.
    main_db(dir)
        .execute("UPDATE sessions SET deleted_at_ms=NULL WHERE id=?", [S])
        .unwrap();
    save("restored");
    copy_main(dir, "before", "main.sqlite");
    killed_at(dir, "after the purge commit");

    // The purge is decided, but this is not the session that was deleted.
    copy_main(dir, "restored", "main.sqlite");
    let old = main_rows(dir);
    let store = start(dir).await;
    let open = ledger(dir).await;
    assert_eq!(store.finish_purges(&open).await.unwrap(), 0);
    assert_eq!(main_rows(dir), old);
    assert_eq!(
        store.worktree_deletion(S).await.unwrap(),
        Evidence::LiveOrUnsupported
    );
    // One from before the move, in which it was deleted too, says nothing either.
    stop(store).await;
    copy_main(dir, "before", "main.sqlite");
    main_db(dir)
        .execute(
            "DELETE FROM settings WHERE key='session_ledger:session:' || ?",
            [S],
        )
        .unwrap();
    let store = start(dir).await;
    assert_eq!(store.finish_purges(&open).await.unwrap(), 0);
    assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
    assert_eq!(
        store.worktree_deletion(S).await.unwrap(),
        Evidence::LiveOrUnsupported
    );
    assert_eq!(main_rows(dir), old);
    // With its own copy it goes on.
    stop(store).await;
    copy_main(dir, "before", "main.sqlite");
    let store = start(dir).await;
    assert_eq!(store.finish_purges(&open).await.unwrap(), 1);
    is_purged(dir, &open, "the right copy");
    drop(open);
    stop(store).await;

    // The purge is over. Both copies still have the session: it is held.
    for copy in ["before", "restored"] {
        copy_main(dir, copy, "main.sqlite");
        for _ in 0..2 {
            let store = start(dir).await;
            let left = store.left_out_sessions().await.unwrap();
            let held = |left: &crate::store::session_marks::LeftOut| {
                format!("{left:?}").contains("deleted for good")
            };
            assert!(left.get(S).is_some_and(held), "{copy}: {left:?}");
            let open = ledger(dir).await;
            assert_eq!(store.finish_purges(&open).await.unwrap(), 0);
            assert_eq!(store.purge_deleted(3).await.unwrap(), 0, "{copy}");
            assert!(!purge(&store, &open).await.unwrap_or(false), "{copy}");
            assert_eq!(
                store.worktree_deletion(S).await.unwrap(),
                Evidence::LiveOrUnsupported,
                "{copy}"
            );
            assert_eq!(main_rows(dir), old, "{copy}");
            stop(store).await;
        }
    }
}

/// Another copy of the main Store, whose session `S` is as `change` leaves it. The purge in
/// the ledger is over, or its first commit is all that has happened.
async fn beside_a_purge(over: bool, change: &[&str]) -> tempfile::TempDir {
    let held = tempfile::tempdir().unwrap();
    let dir = held.path();
    seed(dir).await;
    let db = main_db(dir);
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    drop(db);
    copy_main(dir, "main.sqlite", "copy");
    if over {
        let (store, ledger) = (start(dir).await, ledger(dir).await);
        assert!(purge(&store, &ledger).await.unwrap());
        stop(store).await;
    } else {
        killed_at(dir, "after the purge commit");
    }
    copy_main(dir, "copy", "main.sqlite");
    let db = main_db(dir);
    for change in change {
        db.execute(change, [S]).unwrap();
    }
    held
}

const NO_MARK: &str = "DELETE FROM settings WHERE key='session_ledger:session:' || ?";
const LIVES: &str = "UPDATE sessions SET deleted_at_ms=NULL WHERE id=?";

async fn is_held(dir: &Path, store: &Store, ledger: &Ledger) {
    let left = store.left_out_sessions().await.unwrap();
    assert!(format!("{:?}", left.get(S)).contains("deleted for good"));
    assert_eq!(store.finish_purges(ledger).await.unwrap(), 0);
    assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
    assert_eq!(
        store.worktree_deletion(S).await.unwrap(),
        Evidence::LiveOrUnsupported
    );
    assert!(main_rows(dir).contains(&format!("mark session_ledger:session:{S}")));
}

/// The rows are gone, and nothing outside the databases may follow them.
async fn stays_deleted(dir: &Path, store: &Store, ledger: &Ledger) {
    let left = store.left_out_sessions().await.unwrap();
    assert_eq!(left.keys().collect::<Vec<_>>(), [OTHER]);
    assert_eq!(store.finish_purges(ledger).await.unwrap(), 0);
    assert_eq!(store.worktree_deletion(S).await.unwrap(), Evidence::Kept);
    let rows = main_rows(dir);
    assert!(rows.contains(&format!("purge {S}")) && !rows.contains(&format!("session {S}")));
    assert!(
        !rows.iter().any(|row| row.starts_with("native")),
        "{rows:?}"
    );
    let ledger = ledger_rows(ledger);
    assert!(ledger.contains(&format!("purge {S} 0")), "{ledger:?}");
    assert!(!ledger.contains(&format!("owner {S}")), "{ledger:?}");
}

/// A copy in which the Hub has purged the same session has the same note. Its rows named a
/// worktree that the purge in the ledger does not name.
#[tokio::test(flavor = "multi_thread")]
async fn a_purge_of_another_copy_is_no_receipt() {
    for over in [true, false] {
        let dir = beside_a_purge(over, &[NO_MARK]).await;
        let dir = dir.path();
        let url = format!("sqlite://{}", dir.join("main.sqlite").display());
        // It ran without the ledger, so no start has compared them.
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store
            .execute_for_test(&format!(
                "DELETE FROM session_native_conversations WHERE session_id='{S}'"
            ))
            .await
            .unwrap();
        assert_eq!(store.purge_deleted(3).await.unwrap(), 1);
        let evidence = store.worktree_deletion(S).await.unwrap();
        assert!(matches!(evidence, Evidence::Deleted { .. }), "{evidence:?}");
        stop(store).await;

        let (store, open) = (start(dir).await, ledger(dir).await);
        is_held(dir, &store, &open).await;
        let by = json!("person");
        let settled = store.settle_held_session(&open, S, Side::Deleted, &by);
        settled.await.unwrap();
        stop(store).await;
        drop(open);
        let (store, open) = (start(dir).await, ledger(dir).await);
        stays_deleted(dir, &store, &open).await;
    }
}

/// The copy has the session alive, or deleted at another time.
#[tokio::test(flavor = "multi_thread")]
async fn a_person_can_say_once_that_a_session_stays_deleted() {
    let later = "UPDATE sessions SET deleted_at_ms=2 WHERE id=?";
    for (over, change) in [
        (true, &[LIVES, NO_MARK][..]),
        (true, &[LIVES]),
        (false, &[LIVES, NO_MARK]),
        (false, &[later]),
    ] {
        let dir = beside_a_purge(over, change).await;
        let dir = dir.path();
        let (store, open) = (start(dir).await, ledger(dir).await);
        is_held(dir, &store, &open).await;
        let by = json!("person");
        let before = main_rows(dir);
        for side in [Side::Hub, Side::Actor] {
            let settled = store.settle_held_session(&open, S, side, &by).await;
            assert!(settled.is_err(), "{side:?} would be asked again");
        }
        assert_eq!(main_rows(dir), before);
        let settled = store.settle_held_session(&open, S, Side::Deleted, &by);
        let point = "after a session stayed deleted";
        assert!(faults::failing_at(point, settled).await.is_err());
        stop(store).await;
        drop(open);

        let (store, open) = (start(dir).await, ledger(dir).await);
        let finished = store.finish_purges(&open).await.unwrap();
        assert_eq!(finished, usize::from(!over));
        stop(store).await;
        drop(open);
        for _ in 0..2 {
            let (store, open) = (start(dir).await, ledger(dir).await);
            stays_deleted(dir, &store, &open).await;
            stop(store).await;
        }
    }
}

/// Nobody but the ledger says what goes, and in doubt the worktree stays.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_purge_removes_comes_from_the_ledger_and_belongs_to_nobody_else() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let ledger = ledger(dir).await;
    let found = |change: &'static str, others: &'static [&'static str]| {
        ledger.core::<PurgeTables, _>(WriteClass::Control, move |tx| {
            tx.execute_batch(change)?;
            let others: Vec<String> = others.iter().map(|cwd| (*cwd).into()).collect();
            let found = found::rest(tx, S, &others);
            // Nothing of the change stays.
            Err::<(), _>(anyhow::Error::new(Found(
                found.map_err(|e| format!("{e:#}")),
            )))
        })
    };
    let ask = async |change, others| {
        let error = found(change, others).await.unwrap_err();
        error.downcast::<Found>().unwrap().0
    };
    assert_eq!(ask("", &["/work", "/work/sess-purged-2"]).await, Ok(rest()));
    let kept = Ok(Rest {
        worktree: None,
        ..rest()
    });
    assert_eq!(ask("", &["/work/sess-purged/sub"]).await, kept);
    let shares = "UPDATE core_session_bindings SET cwd='/work/sess-purged' \
                  WHERE session_id='sess-other'";
    assert_eq!(ask(shares, &[]).await, kept);
    // It works below the top of its worktree, and another one beside it.
    let below = "UPDATE core_session_bindings SET cwd='/work/sess-purged/a' \
                 WHERE session_id='sess-purged'";
    assert_eq!(ask(below, &["/work/sess-purged/b"]).await, kept);
    for gone in [
        "UPDATE core_session_parts SET place='leaving'",
        "DELETE FROM core_session_bindings",
        "DELETE FROM core_session_details",
    ] {
        assert!(ask(gone, &[]).await.is_err(), "{gone}");
    }

    let mut purge = Decided {
        session: S.into(),
        generation: 1,
        decision: "d".into(),
        deleted_at_ms: 1,
        rest: rest(),
    };
    purge.rest.natives[0].session_id = OTHER.into();
    let gate = Gate {
        format: TEST_SESSION_STATE,
        writes: &[TEST_SESSION_STATE],
        floor: dir.join("purge-floor.json"),
    };
    let foreign = ledger.core::<PurgeTables, _>(WriteClass::Control, move |tx| {
        decide(tx, &purge, 7, 1, &gate)
    });
    let error = foreign.await.unwrap_err().to_string();
    assert!(error.contains("another session"), "{error}");
}

#[derive(Debug)]
struct Found(Result<Rest, String>);

impl std::fmt::Display for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

impl std::error::Error for Found {}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_purged_before_the_host_refuses_older_releases() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    let before = (main_rows(dir), ledger_rows(&ledger));
    let floor = dir.join("purge-floor.json");
    let older = TEST_SESSION_STATE - 1;
    let text = format!(r#"{{"schema":1,"readerSchema":{older}}}"#);
    std::fs::write(&floor, text).unwrap();
    let error = purge(&store, &ledger).await.unwrap_err().to_string();
    assert_eq!(error, "rollback_release_unverified");
    assert_eq!((main_rows(dir), ledger_rows(&ledger)), before);
    store.purges_for_test(dir);
    assert!(purge(&store, &ledger).await.unwrap());
    let state = ledger_format::inspect_as(&state(dir), older);
    assert!(matches!(state, LedgerState::TooNew(_)), "{state:?}");
}

/// `S` is purged, and then its ledger comes back from before, with `open_work` in it.
async fn older_ledger(dir: &Path, open_work: &str) -> Evidence {
    seed(dir).await;
    let copy = dir.join("before.sqlite3");
    let open = ledger(dir).await;
    open.read(|db| Ok(db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])?))
        .unwrap();
    let store = start(dir).await;
    assert!(purge(&store, &open).await.unwrap());
    let evidence = store.worktree_deletion(S).await.unwrap();
    stop(store).await;
    drop(open);
    // Its writer has closed the files once another one can open them.
    drop(ledger(dir).await);
    drop(ledger(dir).await);
    for end in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(state(dir).join(format!("home.sqlite3{end}")));
    }
    let db = Connection::open(&copy).unwrap();
    db.execute_batch(open_work).unwrap();
    db.close().unwrap();
    std::fs::copy(&copy, state(dir).join("home.sqlite3")).unwrap();
    evidence
}

/// The process dies in between, and the person says it again.
async fn settle_deleted(dir: &Path) {
    let by = json!("person");
    for failing in [true, false] {
        let (store, open) = (start(dir).await, ledger(dir).await);
        let left = store.left_out_sessions().await.unwrap();
        assert!(format!("{:?}", left.get(S)).contains("Unavailable"));
        let shown = store.show_held_session(&open, S).await.unwrap();
        assert_eq!(shown["deleted_for_good"], true, "{shown}");
        let before = (main_rows(dir), ledger_rows(&open));
        for side in [Side::Hub, Side::Actor] {
            let settled = store.settle_held_session(&open, S, side, &by).await;
            assert!(settled.is_err(), "{side:?} would bring it back");
        }
        assert_eq!((main_rows(dir), ledger_rows(&open)), before);
        let settled = store.settle_held_session(&open, S, Side::Deleted, &by);
        if failing {
            let point = "after a purge was noted again";
            assert!(faults::failing_at(point, settled).await.is_err());
        } else {
            settled.await.unwrap();
        }
        stop(store).await;
    }
}

/// The ledger comes back from before the purge. Its actor must not get the session again.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_ledger_ends_the_actor_of_a_purged_session() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let evidence = older_ledger(dir, "").await;
    settle_deleted(dir).await;
    let (store, open) = (start(dir).await, ledger(dir).await);
    let left = store.left_out_sessions().await.unwrap();
    assert_eq!(left.keys().collect::<Vec<_>>(), [OTHER]);
    // The purge was that of this main Store, so its evidence is right.
    assert_eq!(store.worktree_deletion(S).await.unwrap(), evidence);
    let rows = ledger_rows(&open);
    let of_it = rows.iter().filter(|row| row.contains(S));
    let expected = [format!("birth key {S}"), format!("purge {S} 0")];
    assert_eq!(
        of_it.collect::<Vec<_>>(),
        expected.iter().collect::<Vec<_>>()
    );
    assert!(rows.contains(&format!("actor session:{OTHER}")));
}

/// What was open in the older ledger is over: nothing of it is sent, and every text that
/// somebody may look for can still be read.
#[tokio::test(flavor = "multi_thread")]
async fn open_work_in_an_older_ledger_does_not_keep_a_purged_session() {
    let receipt = format!(
        "INSERT INTO actor_components VALUES('session:{S}','matrix.session');
         INSERT INTO log(receipt,actor,revision,state) VALUES(901,'session:{S}',7,x'');
         INSERT INTO log(receipt,actor,revision,state) VALUES(902,'session:{OTHER}',7,x'');"
    );
    let effect = |id: &str, class: i64| {
        let payload = format!(r#"{{"kind":"prompt","text":"{id}"}}"#);
        format!(
            "INSERT INTO effects(effect_id,receipt,class,payload,day,cost)
             VALUES('{id}',901,{class},CAST('{payload}' AS BLOB),1,2);"
        )
    };
    let effects = format!(
        "{receipt} INSERT INTO budget VALUES(1,4,0); {} {}",
        effect("e1", 1),
        effect("e3", 3)
    );
    let message = |id: i64, parked: bool, (receipt, to): (i64, &str)| {
        format!(
            r#"INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms,parked)
               SELECT epoch,'message',{receipt},'session:{to}',
                   CAST('{{"text":"hello {id}"}}' AS BLOB),0,0,{parked} FROM home;"#
        )
    };
    let messages = format!(
        "{receipt} {} {} {}",
        message(1, false, (902, S)),
        message(2, true, (902, S)),
        message(3, false, (901, OTHER))
    );
    let due = |ledger: &Ledger| {
        let handled = [("matrix.session", "prompt")];
        ledger.read(|db| db.due_effects(&handled, i64::MAX, 10))
    };
    for (case, open_work) in [("effects", effects), ("messages", messages)] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        older_ledger(dir, &open_work).await;
        let is_effects = case == "effects";
        let offered = due(&ledger(dir).await).unwrap().len();
        assert_eq!(offered, if is_effects { 2 } else { 0 }, "{case}");
        settle_deleted(dir).await;
        let (store, open) = (start(dir).await, ledger(dir).await);
        let left = store.left_out_sessions().await.unwrap();
        assert_eq!(left.keys().collect::<Vec<_>>(), [OTHER], "{case}");
        assert!(due(&open).unwrap().is_empty(), "{case}");
        let unread = &decision(dir)["unread"];
        assert_eq!(unread["items"], json!([{"id": "draft", "text": "{}"}]));
        if is_effects {
            let ended = "SELECT execution, outcome || may_have_sent || (charged IS NULL) \
                         || length(payload) FROM effects";
            let ended = open.read(|db| Ok(rows(db, ended))).unwrap();
            assert_eq!(ended, ["Abandoned Unknown110"; 2]);
            let texts = [&unread["effects"][0], &unread["effects"][1]];
            assert_eq!(texts.map(|it| &it["payload"]["text"]), ["e1", "e3"]);
        } else {
            let from = format!("session:{OTHER}");
            let of = |id: i64, from: &str, to: &str| {
                let (from, to) = (format!("session:{from}"), format!("session:{to}"));
                json!({"from": from, "to": to, "payload": {"text": format!("hello {id}")}})
            };
            let all = [of(1, OTHER, S), of(2, OTHER, S), of(3, S, OTHER)];
            assert_eq!(unread["messages"], json!(all));
            // Its sender hears that nobody took them, and gets nothing of the session.
            let told = "SELECT recipient, CAST(payload AS TEXT) FROM deliveries \
                        WHERE kind='message' ORDER BY id";
            let told = open.read(|db| Ok(rows(db, told))).unwrap();
            assert_eq!(told.len(), 2);
            assert!(told.iter().all(|it| it.contains("matrix.undelivered")));
            assert!(told[0].starts_with(&from) && told[0].contains("hello 1"));
            assert!(told[1].starts_with(&from) && told[1].contains("hello 2"));
        }
    }
}

/// The draft is in neither place then, and the library waits for an answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_draft_on_its_way_in_an_older_ledger_shows_in_the_trash() {
    let restore = json!({
        "owner": "me", "operation": "op", "session": S, "document": "doc",
        "expected_revision": 1, "expected_trashed_at_ms": 5, "row": "r", "row_key": "k",
    });
    let refused = json!({"type": "refused", "reason": "changed"});
    let moved = json!({"type": "moved"});
    for (direction, restore, answer) in [
        ("give", "NULL".to_owned(), &moved),
        ("give", "NULL".to_owned(), &refused),
        ("take", format!("'{restore}'"), &moved),
    ] {
        let record = json!({
            "moves": {"direction": direction, "draft": "k"}, "answer": answer, "ended": false,
        });
        let document = json!({
            "id": "doc", "kind": "document", "title": "T", "body": "the text", "revision": 1,
            "body_revision": 1, "metadata_revision": 1, "updated_at_ms": 5, "deleted": true,
        });
        let open_work = format!(
            "{} INSERT INTO core_domains VALUES('{}',{});
             INSERT INTO core_library_documents
                 VALUES('me','doc','{document}',5,'{S}',NULL,NULL,0,'{document}');
             INSERT INTO core_library_transfers VALUES('t','me','op','{S}','doc','k',{restore},5);
             INSERT INTO core_session_transfers VALUES('{S}','t','{record}',0);",
            LibraryTables::STEPS.concat(),
            LibraryTables::NAME,
            LibraryTables::STEPS.len(),
        );
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        older_ledger(dir, &open_work).await;
        let trash = |ledger: &Ledger| ledger.read(documents::trashed).unwrap();
        assert!(trash(&ledger(dir).await).is_empty(), "it is hidden");
        settle_deleted(dir).await;
        let (store, open) = (start(dir).await, ledger(dir).await);
        let left = store.left_out_sessions().await.unwrap();
        assert_eq!(left.keys().collect::<Vec<_>>(), [OTHER]);
        assert_eq!(trash(&open), [("me".into(), "doc".into(), 5)]);
        let shown = open.read(|db| documents::document(db, "me", "doc"));
        assert_eq!(shown.unwrap().unwrap().body, "the text");
        assert!(open.read(documents::transfers).unwrap().is_empty());
    }
}

/// A purge was a wish for permanent deletion. So nothing hides what is kept in spite of
/// it, nothing removes it by itself, and a person can really remove it.
#[tokio::test(flavor = "multi_thread")]
async fn kept_texts_of_a_purged_session_go_only_by_the_word_of_a_person() {
    const TEXT: &str = "a very rare sentence";
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let open_work = format!(
        r#"UPDATE core_session_items SET body='{{"text":"{TEXT}"}}' WHERE session_id='{S}'"#
    );
    older_ledger(dir, &open_work).await;
    let (store, open) = (start(dir).await, ledger(dir).await);
    let before = store.show_held_session(&open, S).await.unwrap();
    assert!(before["unread"]["items"][0].to_string().contains(TEXT));
    assert!(store.kept_texts(&open).await.unwrap().is_empty());
    stop(store).await;
    drop(open);
    settle_deleted(dir).await;

    let now = chrono::Utc::now().timestamp_millis();
    let copy = |home: &Path| {
        let copy = json!({"at_ms": now, "main": [[S, TEXT], [OTHER, "stays"]]});
        write_copy(home, "x", copy).unwrap()
    };
    let by = json!("person");
    for failing in [true, false] {
        let (store, open) = (start(dir).await, ledger(dir).await);
        store.connect_by_session(&open, &state(dir));
        store.forget_purged_session_rows().await.unwrap();
        let kept = store.kept_texts(&open).await.unwrap();
        assert_eq!(kept.keys().collect::<Vec<_>>(), [S]);
        assert_eq!(kept[S].texts, 1);
        assert_eq!(kept[S].notes, [before["unread"].clone()]);
        let file = copy(&state(dir));
        for (session, texts) in [(S, 0), (S, 2), (OTHER, 0), (OTHER, 1)] {
            let wrong = store.remove_kept_texts(&open, session, texts, &by).await;
            assert!(wrong.is_err(), "{session} {texts}");
        }
        assert_eq!(store.kept_texts(&open).await.unwrap(), kept);
        let removal = store.remove_kept_texts(&open, S, 1, &by);
        if failing {
            let point = "after the ledger forgot kept texts";
            assert!(faults::failing_at(point, removal).await.is_err());
            std::fs::remove_file(file).unwrap();
        } else {
            let answer = removal.await.unwrap();
            assert!(answer.contains("log files") && answer.contains("backups"));
            let left = std::fs::read_to_string(file).unwrap();
            assert!(!left.contains(TEXT) && left.contains("stays"));
            assert!(store.kept_texts(&open).await.unwrap().is_empty());
        }
        stop(store).await;
        drop(open);
    }
    // The decision itself stays, and so nobody asks again.
    let decision = decision(dir);
    assert_eq!(decision["kept"], "deleted");
    assert_eq!(decision["unread"]["by"], "person");
    drop(ledger(dir).await);
    let text = TEXT.as_bytes();
    for file in ["main.sqlite", "home/home.sqlite3"] {
        for end in ["", "-wal"] {
            let bytes = std::fs::read(dir.join(format!("{file}{end}"))).unwrap_or_default();
            assert_eq!(
                bytes.is_empty(),
                !end.is_empty(),
                "{file}{end}: all was closed"
            );
            assert!(
                !bytes.windows(text.len()).any(|at| at == text),
                "{file}{end}"
            );
        }
    }
    let (store, open) = (start(dir).await, ledger(dir).await);
    let left = store.left_out_sessions().await.unwrap();
    assert_eq!(left.keys().collect::<Vec<_>>(), [OTHER]);
    let unread = "SELECT session_id, unread IS NULL FROM core_purge_sessions";
    let unread: (String, bool) = open
        .read(|db| Ok(db.query_row(unread, [], |row| Ok((row.get(0)?, row.get(1)?)))?))
        .unwrap();
    assert_eq!(unread, (S.to_owned(), true));
}

/// The answer to the person says what the removal does not reach: here a sender has its
/// message again. The text of an effect is gone from the file.
#[tokio::test(flavor = "multi_thread")]
async fn the_answer_of_a_removal_names_what_it_does_not_reach() {
    let (effect, message) = ("text of an effect", "text of a message");
    // Long enough for pages of its own. A short one is written over by chance.
    let long = format!("{effect} ").repeat(2_000);
    let open_work = format!(
        r#"INSERT INTO actor_components VALUES('session:{S}','matrix.session');
           INSERT INTO log(receipt,actor,revision,state) VALUES(901,'session:{S}',7,x'');
           INSERT INTO log(receipt,actor,revision,state) VALUES(902,'session:{OTHER}',7,x'');
           INSERT INTO budget VALUES(1,2,0);
           INSERT INTO effects(effect_id,receipt,class,payload,day,cost)
               VALUES('e1',901,1,CAST('{{"kind":"prompt","text":"{long}"}}' AS BLOB),1,2);
           INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms,parked)
               SELECT epoch,'message',902,'session:{S}',
                   CAST('{{"text":"{message}"}}' AS BLOB),0,0,0 FROM home;"#
    );
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    older_ledger(dir, &open_work).await;
    settle_deleted(dir).await;
    let (store, open) = (start(dir).await, ledger(dir).await);
    store.connect_by_session(&open, &state(dir));
    let kept = store.kept_texts(&open).await.unwrap().remove(S).unwrap();
    let shown = json!(kept.notes).to_string();
    assert!(shown.contains(effect) && shown.contains(message), "{shown}");
    let by = json!("person");
    let removal = store.remove_kept_texts(&open, S, kept.texts, &by);
    let answer = removal.await.unwrap();
    for place in ["a sender", "clean-up", "log files", "backups"] {
        assert!(answer.contains(place), "{answer}");
    }
    stop(store).await;
    drop(open);
    drop(ledger(dir).await);
    let has = |file: &str, text: &str| {
        let bytes = std::fs::read(dir.join(file)).unwrap();
        bytes.windows(text.len()).any(|at| at == text.as_bytes())
    };
    for text in [effect, message] {
        assert!(!has("main.sqlite", text), "{text}");
    }
    assert!(!has("home/home.sqlite3", effect), "it is overwritten");
    assert!(has("home/home.sqlite3", message), "its sender has it");
}

/// A damaged note hides nothing of the other sessions, and stops only the removal of its own.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_note_hides_only_its_own_texts() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let body =
        format!(r#"UPDATE core_session_items SET body='{{"text":"one"}}' WHERE session_id='{S}'"#);
    older_ledger(dir, &body).await;
    settle_deleted(dir).await;
    // The table takes only JSON, but this is a number that nothing here can read.
    let damaged = format!(
        "INSERT INTO settings(key, value, updated_at_ms) \
         VALUES('session_ledger:decision:{OTHER}:1', '{{\"unread\":1e999}}', 1)"
    );
    main_db(dir).execute(&damaged, []).unwrap();
    let (store, open) = (start(dir).await, ledger(dir).await);
    let by = json!("person");
    let early = store.remove_kept_texts(&open, S, 1, &by).await;
    let early = early.unwrap_err().to_string();
    assert!(early.contains("cannot be reached"), "{early}");
    store.connect_by_session(&open, &state(dir));
    let kept = store.kept_texts(&open).await.unwrap();
    assert_eq!(kept.keys().collect::<Vec<_>>(), [OTHER, S]);
    assert!(kept[S].unreadable.is_empty() && kept[S].texts == 1);
    assert!(kept[OTHER].unreadable[0].starts_with("session_ledger:decision:"));
    let refused = store.remove_kept_texts(&open, OTHER, 0, &by).await;
    assert!(refused.unwrap_err().to_string().contains("cannot be read"));
    store.remove_kept_texts(&open, S, 1, &by).await.unwrap();
    let kept = store.kept_texts(&open).await.unwrap();
    assert_eq!(kept.keys().collect::<Vec<_>>(), [OTHER]);
    stop(store).await;
}

/// What the main Store keeps of the word of a person.
fn decision(dir: &Path) -> Value {
    let query = "SELECT value FROM settings WHERE key LIKE 'session_ledger:decision:%'";
    let text: String = main_db(dir).query_row(query, [], |row| row.get(0)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Its rows go with the decision, and its mark with the next sweep.
#[tokio::test(flavor = "multi_thread")]
async fn a_purge_reaches_a_domain_whose_sessions_move_one_by_one() {
    use crate::store::by_session::{choice_tests::move_there, model_tests::CASE};
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    store.connect_by_session(&ledger, &state(dir));
    for id in [S, OTHER] {
        (CASE.main)(&store, id).await.unwrap();
        (CASE.ends)(&store, id).await.unwrap();
        let moved = move_there::<NoteTables>(&store, dir, id, true);
        moved.await.unwrap();
    }
    let there = || {
        let query = "SELECT 'row', session_id FROM core_notes_deliveries \
                     UNION ALL SELECT 'place', session_id FROM core_by_session_places ORDER BY 1, 2";
        ledger.read(|db| Ok(rows(db, query))).unwrap()
    };
    assert_eq!(there().len(), 4);
    assert!(purge(&store, &ledger).await.unwrap());
    assert_eq!(there(), [format!("place {OTHER}"), format!("row {OTHER}")]);
    let marks = async || {
        let mut marks = store.marked_sessions(NoteTables::NAME).await.unwrap();
        marks.sort();
        marks
    };
    assert_eq!(marks().await, [OTHER, S]);
    for _ in 0..2 {
        store.forget_purged_session_rows().await.unwrap();
        assert_eq!(marks().await, [OTHER]);
        assert_eq!(there().len(), 2);
    }
}

/// A session that went back is purged in the main Store. Its key stays used.
#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_takes_the_digests_out_of_a_creation_key() {
    use crate::store::session_marks::births::keyed::Writer;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    store.open_session_ledger(&ledger);
    let request = json!({"prompt": "yes"});
    let digests = [
        hex_sha256(b"key"),
        hex_sha256(request.to_string().as_bytes()),
    ];
    let put = move |tx: &CoreTx<'_, Keys>| {
        let row = "INSERT INTO core_birth_keys VALUES(?,'sess-back',?,'d',1)";
        Ok(tx.execute(row, digests)?)
    };
    ledger.core(WriteClass::Control, put).await.unwrap();
    store
        .execute_for_test(
            "INSERT INTO session_purges(session_id, purged_at_ms) VALUES('sess-back',1)",
        )
        .await
        .unwrap();
    let floor = dir.join("birth-floor.json");
    std::fs::write(&floor, r#"{"schema":1,"readerSchema":9999}"#).unwrap();
    let writer = Writer::for_test(ledger.clone(), floor);
    let retry = async || {
        let create = || panic!("it would be created again");
        let claim = writer.claim(&store, "sess-back", "codex", "key", request.clone(), create);
        claim.await.unwrap_err().to_string()
    };
    assert_eq!(retry().await, "birth already consumed");
    store.forget_purged_session_rows().await.unwrap();
    assert_eq!(birth_key(&ledger, "sess-back"), ("purged".into(), None, 1));
    assert_eq!(birth_key(&ledger, S).0, "r", "its actor has it");
    assert_eq!(retry().await, "creation key already bound");
}

/// An error of the main Store after the decision leaves the rest to the next start or sweep.
#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_finishes_an_open_purge() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    let failed = faults::failing_at("after the purge commit", purge(&store, &ledger));
    assert!(failed.await.is_err());
    assert_eq!(
        store.finish_open_purges().await.unwrap(),
        0,
        "no Home is open"
    );
    store.open_session_ledger(&ledger);
    assert_eq!(store.finish_open_purges().await.unwrap(), 1);
    is_purged(dir, &ledger, "by the sweep");
}

/// Whatever keeps one session, the others go on.
#[tokio::test(flavor = "multi_thread")]
async fn one_refused_session_does_not_stop_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let (store, ledger) = (start(dir).await, ledger(dir).await);
    store.connect_by_session(&ledger, &state(dir));
    store.open_session_ledger(&ledger);
    ledger.install_core::<NoteTables>().unwrap();
    ledger.install_core::<Places>().unwrap();
    let rows_of = |tx: &CoreTx<'_, NoteTables>| {
        for id in ["a-kept", "b-goes"] {
            tx.execute(
                "INSERT INTO core_notes_deliveries VALUES(?1,?1,'done')",
                [id],
            )?;
            tx.execute(
                "INSERT INTO core_by_session_places VALUES('notes',?,'home','g',NULL)",
                [id],
            )?;
        }
        Ok(tx.execute_batch(
            "CREATE TRIGGER core_notes_keep BEFORE DELETE ON core_notes_deliveries
             WHEN OLD.session_id='a-kept' BEGIN SELECT RAISE(ABORT,'it is open'); END",
        )?)
    };
    ledger.core(WriteClass::Control, rows_of).await.unwrap();
    for id in ["a-kept", "b-goes"] {
        let purged =
            format!("INSERT INTO session_purges(session_id,purged_at_ms) VALUES('{id}',1)");
        store.execute_for_test(&purged).await.unwrap();
    }
    let error = store.forget_purged_session_rows().await.unwrap_err();
    assert!(format!("{error:#}").contains("it is open"), "{error:#}");
    let left = "SELECT 'row', session_id FROM core_notes_deliveries";
    let left = ledger.read(|db| Ok(rows(db, left))).unwrap();
    assert_eq!(left, ["row a-kept"]);

    // A purge that was decided, and whose note this release cannot read, comes first.
    let failed = faults::failing_at("after the purge commit", purge(&store, &ledger));
    assert!(failed.await.is_err());
    let unreadable = |tx: &Tx<'_>| {
        let row = "INSERT INTO core_purge_sessions VALUES('a-kept',1,'d',1,'{\"new\":1}',1,NULL)";
        Ok(tx.execute(row, [])?)
    };
    ledger.core(WriteClass::Control, unreadable).await.unwrap();
    assert_eq!(store.finish_open_purges().await.unwrap(), 1);
    assert!(ledger_rows(&ledger).contains(&"purge a-kept 1".to_owned()));
    assert!(ledger_rows(&ledger).contains(&format!("purge {S} 0")));
}
