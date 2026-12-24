//! All that writes notices goes to the ledger in one commit, or nothing does.
use super::*;
use crate::{
    actor_ledger::{Connection, HomeWriter, RecoveryEvidence, Startup},
    agent_model::NoticeKind,
    managed_calls::lifecycle::State,
    store::{
        fixtures::{managed_call, managed_call_in, session, workflow},
        ledger_place::DomainPlace,
        managed_calls::trusted_origin_list,
        preferences::faults::failing_at,
        workflows::types::AdmitWorkflowOutcome,
    },
};

/// An open watch.
const OPEN: &str = "
    INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
        sender_created_at_ms,target_created_at_ms)
    VALUES ('a','b','p','submit',1,'last',1,1);";

struct Start {
    dir: tempfile::TempDir,
    store: Store,
    /// As another process sees it.
    db: Connection,
    ledger: Ledger,
}

impl Start {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        let file = dir.path().join("main.sqlite");
        let url = format!("sqlite://{}?mode=rwc", file.display());
        let store = Store::connect(&url, dir.path().join("artifacts"));
        let store = store.await.unwrap();
        store.migrate().await.unwrap();
        for id in ["a", "b"] {
            store.insert_session(&session(id)).await.unwrap();
        }
        let (queued, request) = managed_call(["a", "c", "k", "r"], "look", true, 1);
        store.admit_managed_call(&queued, &request).await.unwrap();
        let run = store.admit_workflow(workflow("w", "a", 1)).await.unwrap();
        assert!(matches!(run, AdmitWorkflowOutcome::Admitted(_)));
        let db = Connection::open(file).unwrap();
        db.execute_batch(OPEN).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let home = dir.path().join("home");
        let writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
        let start = Self {
            dir,
            store,
            db,
            ledger: Ledger::start(writer),
        };
        start.reads(ledger_format::WORKFLOWS);
        start
    }

    fn reads(&self, reader: u32) {
        let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
        std::fs::write(self.dir.path().join("floor"), text).unwrap();
    }

    async fn moves(&self, hold: &NoticeHold) -> Result<()> {
        let (home, floor) = (self.dir.path().join("home"), self.dir.path().join("floor"));
        self.store
            .move_notices_for_test(hold, &home, &self.ledger, &floor)
            .await
    }

    async fn places(&self) -> [DomainPlace; 5] {
        [
            self.store.place_of::<CallTables>().await,
            self.store.place_of::<TaskTables>().await,
            self.store.place_of::<WorkflowTables>().await,
            self.store.place_of::<WatchTables>().await,
            self.store.place_of::<NoticeTables>().await,
        ]
    }

    /// Whether the main Store takes changes: the end of the call, a new watch, a
    /// change of the old one, a change of the call and the start of the workflow.
    fn takes(&self) -> [bool; 5] {
        [
            "INSERT INTO managed_call_notices(completion_id,call_id,parent_session_id,state,
                 created_at_ms,updated_at_ms) VALUES ('call-notice:c','c','a','enqueued',1,1)",
            "INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
                 sender_created_at_ms,target_created_at_ms)
             VALUES ('a','b','q','submit',1,'last',1,1)",
            "UPDATE peer_watches SET terminal='{}'",
            "UPDATE managed_agent_calls SET revision=revision+1",
            "UPDATE workflows SET state='running'",
        ]
        .map(|change| {
            let probe = self.db.unchecked_transaction().unwrap();
            probe.execute(change, []).is_ok()
        })
    }
}

#[tokio::test]
async fn all_that_writes_notices_moves_in_one_commit() {
    let start = Start::new().await;
    let hold = start.store.hold_notices().unwrap();
    for point in ["after the mark", "before the ledger commit"] {
        assert!(failing_at(point, start.moves(&hold)).await.is_err());
        assert_eq!(start.places().await, [DomainPlace::Main; 5], "{point}");
        assert_eq!(start.takes(), [true; 5], "{point}");
    }
    // The commit decides, also when its answer is lost.
    let moved = failing_at("after the ledger commit", start.moves(&hold));
    moved.await.unwrap();
    for _ in 0..2 {
        assert_eq!(start.places().await, [DomainPlace::Home; 5]);
        assert_eq!(start.takes(), [false; 5]);
        start.moves(&hold).await.unwrap();
    }
    // Deleting a session still takes its old rows with it.
    start.db.execute("DELETE FROM peer_watches", []).unwrap();
}

/// One row that does not fit keeps all of them in the main Store, wherever it is.
/// A call can still end then, and its notice is written with it.
#[tokio::test]
async fn one_row_that_does_not_fit_keeps_everything_where_it_is() {
    for (change, why) in [
        (
            "UPDATE peer_watches SET terminal='{\"kind\":\"discard\"}'",
            "it has ended",
        ),
        (
            "UPDATE managed_agent_calls SET document_sha256='x'",
            "the call c",
        ),
        (
            "INSERT INTO workflow_events(workflow_id,seq,kind,body,created_at_ms)
             VALUES ('w',2,'log','x',1)",
            "the workflow w",
        ),
        (
            // Fits by itself, and is refused by the ledger, in the same commit.
            "INSERT INTO standalone_browsers(owner_user_id,browser_id,label,machine_id,
                 instance_id,position,created_ms,revision)
             VALUES ('o','brw-1','x','m','i',1,1,1),('u','brw-1','x','m','i',1,1,1)",
            "UNIQUE",
        ),
    ] {
        let start = Start::new().await;
        start.db.execute(change, []).unwrap();
        let hold = start.store.hold_notices().unwrap();
        let refused = start.moves(&hold).await.unwrap_err();
        assert!(format!("{refused:#}").contains(why), "{refused:#}");
        assert_eq!(start.places().await, [DomainPlace::Main; 5], "{why}");
        assert_eq!(start.takes(), [true; 5], "{why}");
        for table in [
            "calls_records",
            "watches_rows",
            "notices_rows",
            "workflows_runs",
        ] {
            let sql = format!("SELECT count(*) FROM core_{table}");
            let rows = start.ledger.read(|db| {
                let there = "SELECT count(*) FROM sqlite_schema WHERE name=?";
                let name = format!("core_{table}");
                let there: i64 = db.query_row(there, [name], |row| row.get(0))?;
                if there == 0 {
                    return Ok(0);
                }
                Ok(db.query_row(&sql, [], |row| row.get::<_, i64>(0))?)
            });
            assert_eq!(rows.unwrap(), 0, "{why}: {table}");
        }
        if why.contains("call") {
            continue;
        }
        let queued = start.store.managed_call("a", "c").await.unwrap().unwrap();
        let failed = managed_call_in(&queued, State::Failed, 3);
        assert!(
            start
                .store
                .advance_managed_call(&queued, &failed)
                .await
                .unwrap()
        );
        let notice = start.store.call_notice_delivery("a", "c").await.unwrap();
        assert!(notice.is_some(), "{why}");
    }
}

/// Each of them, or none: also in what a release writes and a host allows.
#[tokio::test]
async fn one_format_alone_moves_nothing() {
    let start = Start::new().await;
    let hold = start.store.hold_notices().unwrap();
    for format in ledger_format::NOTICE_WRITERS {
        start.reads(format - 1);
        let early = start.moves(&hold).await.unwrap_err();
        assert!(format!("{early:#}").contains("rollback_release_unverified"));
    }
    start.reads(ledger_format::WORKFLOWS);
    // As soon as this process may have one of them in hand, it is too late.
    start.store.calls_may_run();
    let late = start.moves(&hold).await.unwrap_err();
    assert!(format!("{late:#}").contains("only while the Controller starts"));
    assert_eq!(start.places().await, [DomainPlace::Main; 5]);
}

/// What a start of this release does with a host that would allow all of them: the
/// formats are not among those that it writes.
#[tokio::test]
async fn a_start_of_this_release_moves_no_work() {
    let start = Start::new().await;
    let floor = start.dir.path().join("floor");
    let dump = |db: &Connection| {
        let mut all = db.prepare("SELECT name||coalesce(sql,'') FROM sqlite_schema ORDER BY 1")?;
        let all = all.query_map([], |row| row.get(0))?;
        Ok(all.collect::<Result<Vec<String>, _>>()?)
    };
    let (main, home) = (dump(&start.db).unwrap(), start.ledger.read(dump).unwrap());
    for format in ledger_format::NOTICE_WRITERS {
        assert!(!ledger_format::WRITES.contains(format), "{format}");
    }
    let waits = start.store.hold_notices_at_start(Some(&floor)).await;
    assert!(waits.unwrap().is_none(), "nothing waits");
    let hold = start.store.hold_notices().unwrap();
    let directory = start.dir.path().join("home");
    let moved = start
        .store
        .move_notices(&hold, &directory, &start.ledger, &floor);
    let refused = format!("{:#}", moved.await.unwrap_err());
    assert!(refused.contains("rollback_release_unverified"), "{refused}");
    assert_eq!(start.places().await, [DomainPlace::Main; 5]);
    assert_eq!(start.takes(), [true; 5]);
    assert_eq!(dump(&start.db).unwrap(), main);
    assert_eq!(start.ledger.read(dump).unwrap(), home);
}

/// What a later start finds out before anything else, with the Home still closed.
#[tokio::test]
async fn a_start_finds_them_where_they_are() {
    let start = Start::new().await;
    let home = start.dir.path().join("home");
    let floor = start.dir.path().join("floor");
    let store = async || {
        let file = start.dir.path().join("main.sqlite");
        let url = format!("sqlite://{}", file.display());
        let store = Store::connect(&url, start.dir.path().join("artifacts"));
        store.await.unwrap()
    };
    let located = async || {
        let store = store().await;
        let found = store.locate_notices(Some(&home), Some(&floor)).await;
        found.unwrap();
        let places = store.notice_places().await.map(|(_, place)| place);
        assert!(places.iter().all(|place| *place == places[0]), "{places:?}");
        (store, places[0])
    };
    let call = async |store: &Store| {
        let call = store.managed_call("a", "c").await;
        call.map(|call| serde_json::to_value(call).unwrap())
    };
    // Beside the open ledger, so that only a reader by its path sees it.
    let aside = home.join("aside");
    std::fs::create_dir(&aside).unwrap();
    let swap = |from: &std::path::Path, to: &std::path::Path| {
        for name in ["home.sqlite3", "home.sqlite3-wal", "home.sqlite3-shm"] {
            let _ = std::fs::rename(from.join(name), to.join(name));
        }
    };
    let damage = |bytes: &[u8]| {
        swap(&home, &aside);
        std::fs::write(home.join("home.sqlite3"), bytes).unwrap();
    };
    let repair = || swap(&aside, &home);
    let broken = b"damaged".repeat(1_000);

    let (first, place) = located().await;
    assert_eq!(place, DomainPlace::Main);
    let before = call(&first).await.unwrap();
    assert!(before.is_object());
    // Without a mark, a damaged ledger says something only if it can have them.
    for (reader, expected) in [
        (Some(ledger_format::EXPERIMENTS), DomainPlace::Main),
        (None, DomainPlace::Main),
        (Some(ledger_format::WORKFLOWS), DomainPlace::Unreadable),
        (Some(0), DomainPlace::Unreadable),
    ] {
        match reader {
            Some(reader) => start.reads(reader),
            None => std::fs::remove_file(&floor).unwrap(),
        }
        damage(&broken);
        let (_, place) = located().await;
        repair();
        assert_eq!(place, expected, "{reader:?}");
    }

    start.reads(ledger_format::WORKFLOWS);
    let hold = start.store.hold_notices().unwrap();
    start.moves(&hold).await.unwrap();
    let (next, place) = located().await;
    assert_eq!(place, DomainPlace::Home);
    assert_eq!(call(&next).await.unwrap(), before);
    next.connect_notice_rows(&start.ledger).await.unwrap();
    assert_eq!(call(&next).await.unwrap(), before);
    // Moved, so the floor does not matter any more.
    start.reads(ledger_format::EXPERIMENTS);
    damage(&broken);
    let (torn, place) = located().await;
    assert_eq!(place, DomainPlace::Unreadable);
    let asked = call(&torn).await.unwrap_err();
    assert!(asked.is::<crate::store::LedgerUnavailable>(), "{asked:#}");
    repair();
    let store = store().await;
    store.locate_notices(None, Some(&floor)).await.unwrap();
    let places = store.notice_places().await.map(|(_, place)| place);
    assert_eq!(places, [DomainPlace::Lost; 5]);
}

/// Nobody could decide about a queued copy without a row, so nothing moves until it has
/// left the queue. A message of a client with such an ID is no copy.
#[tokio::test]
async fn a_queued_copy_without_its_row_keeps_everything_where_it_is() {
    let start = Start::new().await;
    let hold = start.store.hold_notices().unwrap();
    let queue = |rows: &str| {
        let change = "UPDATE sessions SET queue=? WHERE id='a'";
        start.db.execute(change, [rows]).unwrap();
    };
    let origin = trusted_origin_list(NoticeKind::Peer);
    let peer = format!(
        r#"[{{"id":"1","text":"x","cmid":"session-notice:gone","origin":{}}}]"#,
        origin.trim_matches('\'')
    );
    let run = r#"[{"id":"1","text":"x","cmid":"m"},
        {"id":"2","text":"x","cmid":"workflow-notice:gone"}]"#;
    for copy in [run, &peer] {
        queue(copy);
        let refused = start.moves(&hold).await.unwrap_err();
        assert!(format!("{refused:#}").contains("has no row"), "{refused:#}");
        assert_eq!(start.places().await, [DomainPlace::Main; 5]);
        assert_eq!(start.takes(), [true; 5]);
    }
    queue(
        r#"[{"id":"1","text":"x","cmid":"m"},{"id":"2","text":"x"},
            {"id":"3","text":"x","cmid":"session-notice:mine","origin":{"kind":"owner"}},
            {"id":"4","text":"x","cmid":"session-notice:old"}]"#,
    );
    start.moves(&hold).await.unwrap();
    assert_eq!(start.places().await, [DomainPlace::Home; 5]);
}
