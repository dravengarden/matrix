//! What the main Store still takes once new watches are kept in the ledger.
use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{fixtures::session, preferences::faults::failing_at},
};

const ADD: &str = "INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
         sender_created_at_ms,target_created_at_ms)
     VALUES ('a','b','new','submit',1,'g',1,1)";
const CHANGE: &str = "UPDATE peer_watches SET terminal='{}'";
const END: &str = "DELETE FROM peer_watches";

#[tokio::test]
async fn old_watches_end_in_the_main_store_and_new_ones_do_not_begin_there() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let floor = dir.path().join("floor");
    let reads = |reader: u32| {
        let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
        std::fs::write(&floor, text).unwrap();
    };
    let file = dir.path().join("main.sqlite");
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let store = Store::connect(&url, dir.path().join("artifacts"));
    let store = store.await.unwrap();
    store.migrate().await.unwrap();
    for id in ["a", "b"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    let db = Connection::open(file).unwrap();
    db.execute_batch(&ADD.replace("new", "old")).unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
    let ledger = Ledger::start(writer);
    let takes = || {
        [ADD, CHANGE, END].map(|change| {
            let probe = db.unchecked_transaction().unwrap();
            probe.execute(change, []).is_ok()
        })
    };

    reads(ledger_format::WATCHES);
    let now = store.move_watches(&home, &ledger, &floor).await;
    assert!(now.is_err(), "this release does not write the format");
    reads(ledger_format::WATCHES - 1);
    let early = store.move_watches_for_test(&home, &ledger, &floor).await;
    assert!(early.is_err());
    reads(ledger_format::WATCHES);
    for point in ["after the mark", "before the ledger commit"] {
        let moved = failing_at(point, store.move_watches_for_test(&home, &ledger, &floor));
        assert!(moved.await.is_err());
        assert_eq!(takes(), [true; 3], "{point}");
    }
    for _ in 0..2 {
        store
            .move_watches_for_test(&home, &ledger, &floor)
            .await
            .unwrap();
        assert_eq!(takes(), [false, true, true]);
    }
}
