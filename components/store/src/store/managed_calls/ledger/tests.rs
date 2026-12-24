use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

use super::*;
use crate::store::managed_calls::history::CompletedCall;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    managed_calls::lifecycle::State,
    store::{
        fixtures::{managed_call, managed_call_in, session},
        preferences::faults::failing_at,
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
            State::Completed,
            State::Failed,
            State::Cancelled,
        ][rng.gen_range(0..5)];
        let next = managed_call_in(&all[at], next, step);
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

async fn finish(store: &Store, all: &mut [Record], but: usize) {
    let open = all.iter_mut().filter(|call| !call.state.terminal());
    for call in open.skip(but) {
        let next = managed_call_in(call, State::Failed, 500);
        assert!(store.advance_managed_call(call, &next).await.unwrap());
        *call = next;
    }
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

#[tokio::test]
async fn only_ended_calls_move() {
    for seed in 0..6 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let ledger = home(dir.path());
        let (path, floor) = (dir.path().join("home"), dir.path().join("floor"));
        let reads = |reader: u32| {
            let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
            std::fs::write(&floor, text).unwrap();
        };
        let mut all = history(&store, &mut rng).await;
        for call in all.iter().filter(|call| call.state.terminal()).step_by(4) {
            let parent = &call.placement.parent_session_id;
            let hidden = store.dismiss_managed_call(parent, &call.call_id, true);
            assert!(hidden.await.unwrap());
        }
        let ids = ["a", "call-last", "child-last", "last"];
        let (last, request) = managed_call(ids, "look", true, 400);
        store.admit_managed_call(&last, &request).await.unwrap();
        all.push(last);
        finish(&store, &mut all[..], 1).await;
        let last = all.iter().position(|call| !call.state.terminal()).unwrap();

        reads(ledger_format::CALLS);
        assert!(store.move_calls(&path, &ledger, &floor).await.is_err());
        let open = store.move_calls_for_test(&path, &ledger, &floor).await;
        assert!(format!("{:#}", open.unwrap_err()).contains("1 calls are not over"));
        finish(&store, &mut all[last..=last], 0).await;
        reads(ledger_format::CALLS - 1);
        let early = store.move_calls_for_test(&path, &ledger, &floor).await;
        assert!(early.is_err());
        reads(ledger_format::CALLS);
        let id = all[last].call_id.clone();
        let parent = all[last].placement.parent_session_id.clone();
        for (point, hide) in [
            ("after the mark", true),
            ("before the ledger commit", false),
        ] {
            let moved = failing_at(point, store.move_calls_for_test(&path, &ledger, &floor));
            assert!(moved.await.is_err(), "{point}");
            let hidden = store.dismiss_managed_call(&parent, &id, hide).await;
            assert!(hidden.unwrap(), "a failed move holds nothing up");
        }
        let main = CallTables::read_main(&store).await.unwrap();
        for _ in 0..2 {
            let moved = store.move_calls_for_test(&path, &ledger, &floor).await;
            moved.unwrap();
            assert!(ledger.read(CallTables::read).unwrap() == main);
        }
        same_answers(&store, &ledger, &all).await;
        let late = store.dismiss_managed_call(&parent, &id, true).await;
        assert!(late.is_err());
        let (late, request) = managed_call(["a", "late", "late", "late"], "look", true, 900);
        assert!(store.admit_managed_call(&late, &request).await.is_err());
    }
}

/// Another call may have changed the rows between the decision and its commit.
#[test]
fn the_commit_looks_again() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = home(dir.path());
    ledger.install_core::<CallTables>().unwrap();
    let write = |write: &dyn Fn(&Tx<'_>) -> Result<()>| {
        ledger.write(WriteClass::Control, |home| {
            home.core::<CallTables, _>(write)
        })
    };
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
    write(&|tx| admit(tx, &one)).unwrap();
    for taken in [
        ["a", "c1", "k9", "r9"],
        ["a", "c9", "k1", "r9"],
        ["a", "c9", "k9", "r1"],
    ] {
        assert!(write(&|tx| admit(tx, &new(taken))).is_err(), "{taken:?}");
    }
    write(&|tx| admit(tx, &two)).unwrap();
    // Both reviews want to run for the same input. The second one is told so.
    let said = |entry: &Entry| {
        ledger
            .read(|db| source(db, &entry.record, "input"))
            .unwrap()
    };
    let (first, second) = (said(&one), said(&two));
    assert_eq!((first.call.as_str(), second.call.as_str()), ("c1", "c2"));
    write(&|tx| reserve(tx, &one.record, "input", &first)).unwrap();
    assert!(write(&|tx| reserve(tx, &two.record, "input", &second)).is_err());
    let second = said(&two);
    assert_eq!(second.call, "c1");
    write(&|tx| reserve(tx, &two.record, "input", &second)).unwrap();
    assert!(write(&|tx| forget(tx, "c1")).is_err());
    let mut ended = one.clone();
    ended.record = managed_call_in(&one.record, State::Failed, 2);
    write(&|tx| change(tx, 1, &ended)).unwrap();
    assert!(write(&|tx| change(tx, 1, &ended)).is_err());
    write(&|tx| forget(tx, "c1")).unwrap();
    assert!(ledger.read(|db| reads::one(db, "c1")).unwrap().is_none());
    assert_eq!(
        said(&two).call,
        "c2",
        "nothing refers to a call that is gone"
    );
}
