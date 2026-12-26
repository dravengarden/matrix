use std::{
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::json;

use super::*;
use crate::{
    actor_ledger::{HomeWriter, LedgerBusy, RecoveryEvidence, Startup},
    session_binding, session_details,
    store::{
        ledger_place::model_tests::ModelTables,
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
     UNION ALL SELECT 'detail', session_id FROM core_session_details \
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
            execution: "host-b".into(),
            incarnation: "current".into(),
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
    // No release makes these tables yet.
    let rest = |tx: &Tx<'_>| {
        let tx = tx.of::<SessionTables>();
        tx.execute_batch(session_binding::rows::STEP)?;
        Ok(tx.execute_batch(session_details::rows::STEP)?)
    };
    ledger.core(WriteClass::Control, rest).await.unwrap();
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
                    for row in [
                        "core_birth_keys VALUES(?1,?1,'r','d',1)",
                        "core_session_parts VALUES(?,'actor',1)",
                        "core_session_bindings(session_id,revision,agent_no,cwd) VALUES(?,1,1,'/')",
                        "core_session_natives VALUES(?,'n',1,1,NULL,NULL)",
                        "core_session_workers VALUES(?,'e',1,NULL,NULL,NULL,'ended',1,'/',0)",
                        "core_session_details VALUES(?,'column','title','\"t\"',NULL)",
                        "core_session_completions VALUES(?,0,'m',1,1)",
                    ] {
                        tx.execute(&format!("INSERT INTO {row}"), [id])?;
                    }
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

const fn at_rest(rest: Rest) -> AtRest {
    AtRest { rest, revision: 7 }
}

/// The next sweep tries again when the writer is still busy with something else.
async fn purge(store: &Store, ledger: &Ledger) -> Result<bool> {
    loop {
        let purge = store.purge_moved(ledger, S, 3, |_, _| Ok(at_rest(rest())));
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
            format!("worktree {S} host-a host-b current"),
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
    let rest_of = |_: &Tx<'_>, _| -> Result<AtRest> { panic!("nobody asks for it") };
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
            execution: "host-b".into(),
            incarnation: "current".into(),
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
