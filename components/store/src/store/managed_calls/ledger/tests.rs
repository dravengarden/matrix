use std::{collections::BTreeSet, os::unix::process::ExitStatusExt as _};

use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

use super::*;
use crate::store::managed_calls::history::CompletedCall;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    managed_calls::lifecycle::State,
    store::{
        fixtures::{managed_call, managed_call_in, session},
        preferences::faults::{KILL_AT, failing_at},
    },
};

const PARENTS: [&str; 2] = ["a", "b"];

async fn store(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    for id in PARENTS {
        store.insert_session(&session(id)).await.unwrap();
    }
    store
}

fn home(dir: &Path) -> Ledger {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap())
}

/// Calls in every state, some of them repeated, reserved, dismissed or read.
async fn history(store: &Store, rng: &mut StdRng) -> Vec<Record> {
    let mut all: Vec<Record> = Vec::new();
    for step in 0..120_i64 {
        let open: Vec<_> = (0..all.len())
            .filter(|at| !all[*at].state.terminal())
            .collect();
        if open.is_empty() || rng.gen_bool(0.3) {
            let parent = PARENTS[rng.gen_range(0..2)];
            let call = format!("call-{step}");
            let child = format!("child-{parent}-{}", rng.gen_range(0..5));
            let request = format!("r{}", rng.gen_range(0..60));
            let ids = [parent, call.as_str(), child.as_str(), request.as_str()];
            let (record, request) = managed_call(ids, "look", rng.gen_bool(0.5), step);
            let turn = rng.gen_bool(0.8).then(|| rng.gen_range(0..3));
            let kept = store.admit_managed_call_in_turn(&record, &request, turn);
            if kept.await.is_ok_and(|kept| kept.call_id == call) {
                all.push(record);
            }
            continue;
        }
        let at = open[rng.gen_range(0..open.len())];
        if rng.gen_bool(0.3) {
            let input = format!("input-{}", rng.gen_range(0..2));
            store.reserve_review_input(&all[at], &input).await.unwrap();
        }
        let next = [
            State::Starting,
            State::Running,
            State::WaitingInput,
            State::Stopping,
            State::Completed,
            State::Failed,
            State::Cancelled,
        ][rng.gen_range(0..7)];
        // Most calls get to run.
        let next = match all[at].state {
            State::Queued if rng.gen_bool(0.5) => State::Starting,
            State::Starting if rng.gen_bool(0.5) => State::Running,
            State::Running if rng.gen_bool(0.3) => State::WaitingInput,
            _ => next,
        };
        let mut next = managed_call_in(&all[at], next, step);
        if rng.gen_bool(0.1) {
            next = managed_call_in(&all[at], all[at].state, step);
            next.cancel_requested_at_ms = Some(step);
        }
        if store
            .advance_managed_call(&all[at], &next)
            .await
            .unwrap_or(false)
        {
            all[at] = next;
        }
    }
    all
}

fn records(entries: Vec<Entry>) -> Vec<Record> {
    entries.into_iter().map(|entry| entry.record).collect()
}

/// Every question about calls has the same answer in both places.
async fn same_answers(store: &Store, ledger: &Ledger, all: &[Record]) {
    let same = |same: bool, what: &str| assert!(same, "{what} differs");
    let children: Vec<String> = all
        .iter()
        .map(|call| call.child_session_id.clone())
        .collect();
    for parent in PARENTS {
        for call in all {
            let id = call.call_id.as_str();
            let own = call.placement.parent_session_id == parent;
            let entry = ledger.read(|db| reads::one(db, id)).unwrap().unwrap();
            if own {
                let main = store.managed_call(parent, id).await.unwrap().unwrap();
                same(entry.record == main, id);
                let main = store.managed_call_input(parent, id).await.unwrap().unwrap();
                same(entry.request == main, "the request");
                let main = store.managed_call_dismissed(parent, id).await.unwrap();
                same(entry.dismissed == main, "dismissed");
                let main = store.managed_call_owner_turn(parent, id).await.unwrap();
                same(entry.owner_turn == main, "the turn");
                let main = store.call_notice_delivery(parent, id).await.unwrap();
                same(entry.told == main.is_some(), "told");
                let main = store.review_input_source(parent, id).await.unwrap();
                let source = ledger.read(|db| reads::source(db, parent, id)).unwrap();
                same(source == main.map(|main| main.call_id), "the source");
            }
            let page = ledger.read(|db| reads::page(db, parent, Some(id))).unwrap();
            let main = store.managed_calls(parent, Some(id)).await.unwrap();
            same(records(page) == main, "the page");
            let request = call.request_id.as_str();
            let entry = ledger
                .read(|db| reads::by_request(db, parent, request))
                .unwrap();
            let main = store.managed_call_request(parent, request).await.unwrap();
            same(entry.map(|entry| entry.record) == main, "the request");
            for id in [id, request, &call.child_session_id] {
                let entry = ledger.read(|db| reads::find(db, parent, id)).unwrap();
                let main = store.find_managed_call_for_escalation(parent, id);
                let entry = entry.map(|entry| (entry.record, entry.owner_turn));
                same(entry == main.await.unwrap(), "the escalation");
            }
        }
        for child in &children {
            let last = |last| ledger.read(|db| reads::of_child(db, parent, child, last));
            let main = store.managed_child(parent, child).await.unwrap();
            same(
                last(true).unwrap().map(|entry| entry.record) == main,
                "last",
            );
            let main = store.managed_child_first(parent, child).await.unwrap();
            same(
                last(false).unwrap().map(|entry| entry.record) == main,
                "first",
            );
            let rounds = ledger.read(|db| reads::rounds(db, parent, child)).unwrap();
            let main = store.managed_child_rounds(parent, child).await.unwrap();
            assert_eq!(rounds, main);
        }
        for turn in 0..4 {
            let count = ledger.read(|db| reads::turn_count(db, parent, turn));
            let main = store.managed_call_turn_count(parent, turn).await.unwrap();
            assert_eq!(count.unwrap(), main);
            let reviews = ledger.read(|db| reads::turn_reviews(db, parent, turn));
            let main = store.managed_turn_reviews(parent, turn).await.unwrap();
            same(reviews.unwrap() == main, "the reviews of a turn");
        }
        let page = ledger.read(|db| reads::page(db, parent, None)).unwrap();
        let main = store.managed_calls(parent, None).await.unwrap();
        same(records(page) == main, "the list");
        let counts = ledger.read(|db| reads::counts(db, parent)).unwrap();
        assert_eq!(counts, store.managed_call_counts(parent).await.unwrap());
    }
    let active = records(ledger.read(reads::active).unwrap());
    same(
        active == store.active_managed_calls().await.unwrap(),
        "active",
    );
    let ended = ledger.read(|db| reads::ended(db, 20)).unwrap();
    let ended = ended
        .into_iter()
        .map(|entry| (entry.record, entry.owner_turn));
    let main = store.terminal_managed_calls_for_reconciliation(20);
    same(ended.collect::<Vec<_>>() == main.await.unwrap(), "ended");
    for after in [0, 7] {
        let page = ledger.read(|db| reads::completed(db, after, 5)).unwrap();
        let main = store.completed_calls(after, 5).await.unwrap();
        let of = |page: Vec<CompletedCall>| -> Vec<_> {
            let rows = page.into_iter();
            rows.map(|row| (row.admission_order, row.document, row.request_document))
                .collect()
        };
        assert_eq!(of(page), of(main));
    }
}

/// What was told is settled, and the notices are in the ledger.
async fn notices_first(store: &Store, path: &Path, ledger: &Ledger, floor: &Path) {
    let settled = "UPDATE managed_call_notices SET state='consumed'";
    store.execute_for_test(settled).await.unwrap();
    let hold = store.hold_notices().unwrap();
    let moved = store
        .move_notices_for_test(&hold, path, ledger, floor)
        .await;
    moved.unwrap();
}

fn reads_format(floor: &Path, reader: u32) {
    let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
    std::fs::write(floor, text).unwrap();
}

/// Every call moves in the state that it has, or none does.
#[tokio::test]
async fn open_calls_move_as_they_are() {
    let mut states = BTreeSet::new();
    for seed in 0..6 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let ledger = home(dir.path());
        let (path, floor) = (dir.path().join("home"), dir.path().join("floor"));
        store
            .execute_for_test(
                "INSERT INTO session_widget_clears(session_id,generation) VALUES('b',4)",
            )
            .await
            .unwrap();
        let mut all = history(&store, &mut rng).await;
        for call in all.iter().filter(|call| call.state.terminal()).step_by(4) {
            let parent = &call.placement.parent_session_id;
            let hidden = store.dismiss_managed_call(parent, &call.call_id, true);
            assert!(hidden.await.unwrap());
        }
        let ids = ["b", "call-last", "child-last", "last"];
        let (last, request) = managed_call(ids, "look", true, 400);
        store.admit_managed_call(&last, &request).await.unwrap();
        all.push(last);
        states.extend(all.iter().map(|call| call.state.code()));

        reads_format(&floor, ledger_format::CALLS);
        let early = store.move_calls_for_test(&path, &ledger, &floor).await;
        assert!(format!("{:#}", early.unwrap_err()).contains("the notices are not in the ledger"));
        notices_first(&store, &path, &ledger, &floor).await;
        assert!(store.move_calls(&path, &ledger, &floor).await.is_err());
        reads_format(&floor, ledger_format::CALLS - 1);
        let early = store.move_calls_for_test(&path, &ledger, &floor).await;
        assert!(early.is_err());
        reads_format(&floor, ledger_format::CALLS);
        let id = all.iter().find(|call| call.state.terminal()).unwrap();
        let (parent, id) = (&id.placement.parent_session_id, &id.call_id);
        for (point, hide) in [
            ("after the mark", true),
            ("before the ledger commit", false),
        ] {
            let moved = failing_at(point, store.move_calls_for_test(&path, &ledger, &floor));
            assert!(moved.await.is_err(), "{point}");
            let hidden = store.dismiss_managed_call(parent, id, hide).await;
            assert!(hidden.unwrap(), "a failed move holds nothing up");
        }
        let main = CallTables::read_main(&store).await.unwrap();
        for _ in 0..2 {
            let moved = store.move_calls_for_test(&path, &ledger, &floor).await;
            moved.unwrap();
            assert!(ledger.read(CallTables::read).unwrap() == main);
        }
        let last = ledger.read(|db| reads::one(db, "call-last")).unwrap();
        let last = last.unwrap();
        assert_eq!((last.clear_generation, last.told), (4, false));

        // Another process that does not know of the move still sees the old rows.
        let url = format!("sqlite://{}", dir.path().join("main.sqlite").display());
        let unaware = Store::connect(&url, dir.path().join("artifacts")).await;
        let unaware = unaware.unwrap();
        same_answers(&unaware, &ledger, &all).await;
        same_answers(&store, &ledger, &all).await;
        let (late, request) = managed_call(["a", "late", "late", "late"], "look", true, 900);
        for store in [&unaware, &store] {
            let hidden = store.dismiss_managed_call(parent, id, true).await;
            assert!(hidden.is_err());
            assert!(store.admit_managed_call(&late, &request).await.is_err());
        }
    }
    let every = ["queued", "starting", "running", "waiting_input", "stopping"];
    assert!(
        every.iter().all(|state| states.contains(state)),
        "{states:?}"
    );
}

/// One call that the actor could not go on with keeps all of them where they are.
#[tokio::test]
async fn a_call_that_does_not_fit_keeps_all_in_the_main_store() {
    const TOLD: &str = "INSERT INTO managed_call_notices \
        (completion_id,call_id,parent_session_id,state,created_at_ms,updated_at_ms) \
        VALUES('call-notice:c1','c1','a','consumed',1,1)";
    for (change, why) in [
        (TOLD.to_owned(), "it is not over"),
        (
            rewrite("json_set(document,'$.state','paused')"),
            "cannot move",
        ),
        (rewrite("document || ' '"), "in another way"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let ledger = home(dir.path());
        let (path, floor) = (dir.path().join("home"), dir.path().join("floor"));
        reads_format(&floor, ledger_format::CALLS);
        for call in ["c0", "c1"] {
            let (record, request) = managed_call(["a", call, call, call], "look", true, 1);
            store.admit_managed_call(&record, &request).await.unwrap();
        }
        store.execute_for_test(&change).await.unwrap();
        notices_first(&store, &path, &ledger, &floor).await;
        // The checksum is what a release that writes such a row would store.
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        let document = "SELECT document FROM managed_agent_calls WHERE call_id='c1'";
        let document: String = sql::query_scalar(document)
            .fetch_one(&db.pool)
            .await
            .unwrap();
        let digest = checksum(&document);
        let sql =
            format!("UPDATE managed_agent_calls SET document_sha256='{digest}' WHERE call_id='c1'");
        store.execute_for_test(&sql).await.unwrap();

        let moved = store.move_calls_for_test(&path, &ledger, &floor).await;
        let error = format!("{:#}", moved.unwrap_err());
        assert!(error.contains(why) && error.contains("c1"), "{error}");
        assert!(!store.calls_tell_themselves().await.unwrap());
        let (kept, _) = managed_call(["a", "c0", "c0", "c0"], "look", true, 1);
        let next = managed_call_in(&kept, State::Starting, 2);
        assert!(store.advance_managed_call(&kept, &next).await.unwrap());
    }
}

fn rewrite(document: &str) -> String {
    format!("UPDATE managed_agent_calls SET document={document} WHERE call_id='c1'")
}

const DIR: &str = "MATRIX_TEST_CALLS_DIR";
const ONLY_NOTICES: &str = "MATRIX_TEST_CALLS_ONLY_NOTICES";

/// A start that moves the calls.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = std::path::PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let store = store(&dir).await;
    let (path, floor) = (dir.join("home"), dir.join("floor"));
    reads_format(&floor, ledger_format::CALLS);
    let at = Some(path.clone());
    store
        .locate_domain::<NoticeTables>(at.clone())
        .await
        .unwrap();
    store.locate_domain::<CallTables>(at).await.unwrap();
    let ledger = home(&dir);
    if std::env::var_os(ONLY_NOTICES).is_some() {
        return notices_first(&store, &path, &ledger, &floor).await;
    }
    let moved = store.move_calls_for_test(&path, &ledger, &floor).await;
    moved.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_leaves_all_calls_or_none() {
    let (_, module) = module_path!().split_once("::").unwrap();
    let start = |dir: &Path| {
        let mut start = std::process::Command::new(std::env::current_exe().unwrap());
        start
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir)
            .stdout(std::process::Stdio::null());
        start
    };
    for (point, stored) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let first = store(dir).await;
        history(&first, &mut StdRng::seed_from_u64(9)).await;
        let ready = start(dir).env(ONLY_NOTICES, "1").status().unwrap();
        assert!(ready.success(), "{ready}");
        let main = CallTables::read_main(&first).await.unwrap();
        assert!(main.calls.iter().any(Stored::active));
        for kill_at in [point, "never"] {
            let status = start(dir).env(KILL_AT, kill_at).status().unwrap();
            let killed = kill_at != "never";
            assert_eq!(status.signal(), killed.then_some(9), "{point}: {status}");
            assert_eq!(status.success(), !killed, "{point}: {status}");
            assert!(
                CallTables::read_main(&first).await.unwrap() == main,
                "{point}"
            );
            let db = Connection::open(dir.join("home/home.sqlite3")).unwrap();
            let rows = CallTables::read(&db).unwrap();
            if killed && !stored {
                assert!(rows.calls.is_empty(), "{point}");
            } else {
                assert!(rows == main, "{point}");
            }
        }
    }
}

/// Write and commit, or leave no trace.
fn write(ledger: &Ledger, write: impl Fn(&Tx<'_>) -> Result<()> + Send + 'static) -> Result<()> {
    ledger.write(WriteClass::Control, |home| home.core::<CallTables, _>(write))
}

/// Another call may have changed the rows between the decision and its commit.
#[test]
fn the_commit_looks_again() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = home(dir.path());
    ledger.install_core::<CallTables>().unwrap();
    let new = |ids: [&str; 4]| {
        let (record, request) = managed_call(ids, "look", true, 1);
        Entry {
            record,
            request,
            owner_turn: None,
            dismissed: false,
            owner: None,
            clear_generation: 0,
            told: false,
            read: false,
        }
    };
    let one = new(["a", "c1", "k1", "r1"]);
    let two = new(["a", "c2", "k2", "r2"]);
    let put = |entry: Entry| move |tx: &Tx<'_>| admit(tx, &entry);
    write(&ledger, put(one.clone())).unwrap();
    for taken in [
        ["a", "c1", "k9", "r9"],
        ["a", "c9", "k1", "r9"],
        ["a", "c9", "k9", "r1"],
    ] {
        assert!(write(&ledger, put(new(taken))).is_err(), "{taken:?}");
    }
    write(&ledger, put(two.clone())).unwrap();
    // Both reviews want to run for the same input. The second one is told so.
    let said = |entry: &Entry| {
        ledger
            .read(|db| source(db, &entry.record, "input"))
            .unwrap()
    };
    let (first, second) = (said(&one), said(&two));
    assert_eq!((first.call.as_str(), second.call.as_str()), ("c1", "c2"));
    let take = |entry: &Entry, said: &Source| {
        let (entry, said) = (entry.clone(), said.clone());
        move |tx: &Tx<'_>| reserve(tx, &entry.record, "input", &said)
    };
    write(&ledger, take(&one, &first)).unwrap();
    assert!(write(&ledger, take(&two, &second)).is_err());
    let second = said(&two);
    assert_eq!(second.call, "c1");
    write(&ledger, take(&two, &second)).unwrap();
    assert!(write(&ledger, |tx| forget(tx, "c1")).is_err());
    let mut ended = one.clone();
    ended.record = managed_call_in(&one.record, State::Failed, 2);
    let end = || {
        let ended = ended.clone();
        move |tx: &Tx<'_>| change(tx, 1, &ended)
    };
    write(&ledger, end()).unwrap();
    assert!(write(&ledger, end()).is_err());
    write(&ledger, |tx| forget(tx, "c1")).unwrap();
    assert!(ledger.read(|db| reads::one(db, "c1")).unwrap().is_none());
    assert_eq!(
        said(&two).call,
        "c2",
        "nothing refers to a call that is gone"
    );
}

/// The gap between the two moves: such a call goes on, but it cannot end.
#[tokio::test]
async fn a_call_cannot_end_while_only_the_notices_moved() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path()).await;
    let ledger = home(dir.path());
    let (path, floor) = (dir.path().join("home"), dir.path().join("floor"));
    reads_format(&floor, ledger_format::CALLS);
    let (queued, request) = managed_call(["a", "c", "c", "c"], "look", true, 1);
    store.admit_managed_call(&queued, &request).await.unwrap();
    notices_first(&store, &path, &ledger, &floor).await;
    let moved = store.move_calls_for_test(&path, &ledger, &floor);
    let moved = failing_at("before the ledger commit", moved).await;
    assert!(moved.is_err());

    let starting = managed_call_in(&queued, State::Starting, 2);
    assert!(
        store
            .advance_managed_call(&queued, &starting)
            .await
            .unwrap()
    );
    let failed = managed_call_in(&starting, State::Failed, 3);
    let refused = store.advance_managed_call(&starting, &failed).await;
    let refused = format!("{:#}", refused.unwrap_err());
    assert!(
        refused.contains("have moved to the Home ledger"),
        "{refused}"
    );
    let now = store.managed_call("a", "c").await.unwrap().unwrap();
    assert!(now == starting);
}
