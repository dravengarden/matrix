//! The receipts in both places, and every point at which a move can end.
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Admission, MovedReceipts};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    ledger_format,
    store::{Store, preferences::faults::failing_at},
};

const SESSIONS: [&str; 3] = ["one", "two", "trash"];
const START: (i64, String, String) = (i64::MAX, String::new(), String::new());

struct Host {
    dir: tempfile::TempDir,
    url: String,
    store: Store,
}

fn floor(dir: &Path, reader: u32) -> PathBuf {
    let path = dir.join("floor");
    let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
    std::fs::write(&path, text).unwrap();
    path
}

async fn connect(dir: &Path, url: &str) -> Store {
    let store = Store::connect(url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

impl Host {
    /// Three sessions, one of them in the Trash.
    async fn new(url: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        floor(dir.path(), ledger_format::RECEIPTS);
        let file = format!("sqlite://{}/main.sqlite?mode=rwc", dir.path().display());
        let url = url.unwrap_or(&file).to_owned();
        let store = connect(dir.path(), &url).await;
        for id in SESSIONS {
            let meta = crate::store::fixtures::session(id);
            store.insert_session(&meta).await.unwrap();
        }
        store.delete_session("trash").await.unwrap();
        Self { dir, url, store }
    }

    /// Another process with the same main Store.
    async fn restart(&mut self) {
        self.store = connect(self.dir.path(), &self.url).await;
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn ledger(&self) -> Ledger {
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let home = self.home();
        Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap())
    }

    async fn move_there(&self, ledger: &Ledger) -> anyhow::Result<MovedReceipts> {
        let floor = self.dir.path().join("floor");
        self.store
            .move_receipts_for_test(&self.home(), ledger, &floor)
            .await
    }

    /// What a start of a later release does before the Home is open.
    async fn locate(&self) {
        self.store.locate_receipts(Some(self.home())).await.unwrap();
    }

    async fn mark(&self) -> Option<String> {
        self.store
            .moved_mark::<super::ReceiptTables>()
            .await
            .unwrap()
    }
}

struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }
}

/// One random statement, and its answer or its error.
async fn step(store: &Store, choice: &[usize; 6], now_ms: i64) -> String {
    let owner = ["owner", "other"][choice[1] / 4];
    let session = SESSIONS[choice[2]];
    let operation = ["send:1", "sa-1", "sa-2", "op"][choice[3]];
    let hash = ["h", "changed"][choice[4] / 4];
    let unsent = json!({"status": "not_dispatched"});
    let result = [
        json!({"status": "accepted", "b": 1, "a": "ä\u{0}"}),
        unsent.clone(),
        Value::Null,
    ][choice[5]]
        .clone();
    let answer = match choice[0] {
        0..=2 => store
            .admit_agent_operation_at(owner, session, operation, hash, now_ms)
            .await
            .map(|answer| format!("{answer:?}")),
        3 => store
            .lookup_agent_operation(owner, session, operation, hash)
            .await
            .map(|answer| format!("{answer:?}")),
        4 | 5 => store
            .finish_agent_operation(owner, session, operation, &result)
            .await
            .map(|answer| format!("{answer:?}")),
        6 => store
            .agent_operation_receipt(owner, session, operation)
            .await
            .map(|answer| format!("{answer:?}")),
        7 => store
            .retry_unsent_superagent_operation(owner, session, operation, &unsent, hash)
            .await
            .map(|answer| format!("{answer:?}")),
        _ => store
            .superagent_activity(owner, &(now_ms - 3, "sa-1".into(), "one".into()))
            .await
            .map(|answer| format!("{answer:?}")),
    };
    answer.unwrap_or_else(|error| format!("error {error}"))
}

/// The same requests get the same answers in the main Store, in the ledger,
/// after a restart in each, and back in the main Store.
async fn both_places(url: Option<&str>) {
    let (mut moved, stays) = (Host::new(url).await, Host::new(None).await);
    let ledger = moved.ledger();
    let mut numbers = Numbers(12);
    let mut now_ms = 0;
    for phase in 0..6 {
        for _ in 0..200 {
            now_ms += i64::try_from(numbers.below(2)).unwrap();
            let choice = [9, 5, 3, 4, 5, 3].map(|limit| numbers.below(limit));
            let answers = [
                step(&moved.store, &choice, now_ms).await,
                step(&stays.store, &choice, now_ms).await,
            ];
            assert_eq!(answers[0], answers[1], "phase {phase} {choice:?}");
        }
        for owner in ["owner", "other"] {
            assert_eq!(
                moved
                    .store
                    .superagent_activity(owner, &START)
                    .await
                    .unwrap(),
                stays
                    .store
                    .superagent_activity(owner, &START)
                    .await
                    .unwrap()
            );
        }
        match phase {
            0 | 4 => {
                moved.move_there(&ledger).await.unwrap();
                assert_eq!(moved.mark().await.as_deref(), Some("moved"));
            }
            1 => {
                moved.restart().await;
                moved.locate().await;
                // Before the Home is open the receipts answer, and nothing is
                // admitted: a caller gets an error and sends nothing.
                let known = moved.store.superagent_activity("owner", &START).await;
                assert!(!known.unwrap().is_empty());
                let refused = moved
                    .store
                    .admit_agent_operation("owner", "one", "early", "h")
                    .await;
                let refused = refused.unwrap_err();
                assert!(refused.is::<crate::store::LedgerUnavailable>());
                assert!(refused.to_string().ends_with("the Home is not open"));
                moved.store.connect_receipts(&ledger).await.unwrap();
            }
            2 => {
                moved.store.return_receipts(&ledger).await.unwrap();
                assert_eq!(moved.mark().await, None);
            }
            3 => {
                moved.restart().await;
                moved.locate().await;
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn both_places_give_the_same_answers() {
    both_places(None).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_receipts_move_there_and_back() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    both_places(Some(&url)).await;
}

/// The receipts of a session that is gone stay where they are, are counted, and
/// its operations never look new. A session in the Trash is not gone.
#[tokio::test]
async fn receipts_of_deleted_sessions_stay_and_are_reported() {
    let host = Host::new(None).await;
    let admit = |session: &'static str, operation: &'static str| {
        host.store
            .admit_agent_operation("owner", session, operation, "h")
    };
    for (session, operation) in [
        ("one", "a"),
        ("trash", "a"),
        ("gone", "a"),
        ("gone", "b"),
        ("away", "a"),
    ] {
        assert_eq!(admit(session, operation).await.unwrap(), Admission::New);
    }
    let ledger = host.ledger();
    assert_eq!(
        host.move_there(&ledger).await.unwrap(),
        MovedReceipts {
            receipts: 2,
            left_receipts: 3,
            left_sessions: 2,
        }
    );
    let known = Admission::Existing(None);
    assert_eq!(admit("trash", "a").await.unwrap(), known);
    for operation in ["a", "new"] {
        let refused = admit("gone", operation).await.unwrap_err().to_string();
        assert_eq!(refused, "the receipts of this deleted session did not move");
    }
    // Nothing was deleted, and the way back finds them.
    assert_eq!(admit("one", "later").await.unwrap(), Admission::New);
    host.store
        .execute_for_test("DELETE FROM sessions WHERE id='one'")
        .await
        .unwrap();
    host.store.return_receipts(&ledger).await.unwrap();
    for (session, operation) in [("gone", "b"), ("away", "a"), ("one", "later")] {
        assert_eq!(admit(session, operation).await.unwrap(), known);
    }
}

/// A host that could go back to a release from before the format refuses.
#[tokio::test]
async fn nothing_moves_before_the_host_allows_it() {
    let host = Host::new(None).await;
    let ledger = host.ledger();
    let path = floor(host.dir.path(), ledger_format::RECEIPTS - 1);
    let refused = host.store.move_receipts(&host.home(), &ledger, &path).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "rollback_release_unverified"
    );
    let refused = host.move_there(&ledger).await.unwrap_err().to_string();
    assert_eq!(refused, "rollback_release_unverified");
    assert_eq!(host.mark().await, None);
}

/// Wherever a move ends, there or back, the receipt is in one place and an
/// admitted operation is never new again.
#[tokio::test]
async fn a_move_that_fails_leaves_one_place() {
    let known = Admission::Existing(None);
    for (point, arrives) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let host = Host::new(None).await;
        let ledger = host.ledger();
        let admit = |operation: &'static str| {
            host.store
                .admit_agent_operation("owner", "one", operation, "h")
        };
        admit("a").await.unwrap();
        let there = failing_at(point, host.move_there(&ledger)).await;
        assert_eq!(there.is_ok(), arrives, "{point}");
        assert_eq!(host.mark().await.is_some(), arrives, "{point}");
        assert_eq!(admit("a").await.unwrap(), known);
        host.move_there(&ledger).await.unwrap();
        assert_eq!(admit("b").await.unwrap(), Admission::New);

        if point != "after the mark" {
            let back = failing_at(point, host.store.return_receipts(&ledger)).await;
            assert_eq!(back.is_ok(), arrives, "{point}");
            assert_eq!(host.mark().await.is_none(), arrives, "{point}");
            for operation in ["a", "b"] {
                assert_eq!(admit(operation).await.unwrap(), known);
            }
        }
        // A process that ends between two steps leaves this mark.
        host.store
            .set_moved_mark::<super::ReceiptTables>(Some("moving"))
            .await
            .unwrap();
        host.locate().await;
        host.store.connect_receipts(&ledger).await.unwrap();
        for operation in ["a", "b"] {
            assert_eq!(admit(operation).await.unwrap(), known);
        }
    }
}

/// Never an empty answer, never the old rows, and nothing is admitted.
#[tokio::test]
async fn receipts_that_moved_and_are_not_readable_are_lost() {
    for damage in ["missing", "damaged", "no home"] {
        let mut host = Host::new(None).await;
        host.store
            .admit_agent_operation("owner", "one", "a", "h")
            .await
            .unwrap();
        let ledger = host.ledger();
        host.move_there(&ledger).await.unwrap();
        // Another process with the same main Store, which still reads there.
        let other = connect(host.dir.path(), &host.url).await;
        drop(ledger);
        host.restart().await;
        let store = &host.store;
        for suffix in ["-wal", "-shm", ""] {
            let file = host.home().join(format!("home.sqlite3{suffix}"));
            let _ = std::fs::remove_file(&file);
            if suffix.is_empty() && damage == "damaged" {
                std::fs::write(&file, "not a database, not at all").unwrap();
            }
        }
        let home = (damage != "no home").then(|| host.home());
        store.locate_receipts(home).await.unwrap();
        for store in [store, &other] {
            for operation in ["a", "new"] {
                let key = ("owner", "one", operation);
                assert!(
                    store
                        .admit_agent_operation(key.0, key.1, key.2, "h")
                        .await
                        .is_err()
                );
                assert!(
                    store
                        .lookup_agent_operation(key.0, key.1, key.2, "h")
                        .await
                        .is_err()
                );
                assert!(
                    store
                        .agent_operation_receipt(key.0, key.1, key.2)
                        .await
                        .is_err()
                );
                assert!(
                    store
                        .finish_agent_operation(key.0, key.1, key.2, &json!(1))
                        .await
                        .is_err()
                );
            }
            assert!(store.superagent_activity("owner", &START).await.is_err());
        }
        assert_eq!(host.mark().await.as_deref(), Some("moved"));
    }
}

/// While the ledger cannot be read, every answer is "try again" and nothing is
/// admitted. The same process goes on once it can be read.
#[tokio::test]
async fn a_ledger_that_can_be_read_again_needs_no_restart() {
    let mut host = Host::new(None).await;
    let key = ("owner", "one", "a", "h");
    let known = Admission::Existing(None);
    let first = host
        .store
        .admit_agent_operation(key.0, key.1, key.2, key.3)
        .await;
    assert_eq!(first.unwrap(), Admission::New);
    let ledger = host.ledger();
    host.move_there(&ledger).await.unwrap();
    drop(ledger);
    host.restart().await;
    let path = host.home().join("home.sqlite3");
    // The log would still answer, so all of it goes into the file first.
    let folded = rusqlite::Connection::open(&path).unwrap();
    folded
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    drop(folded);
    let file = std::fs::read(&path).unwrap();
    std::fs::write(&path, "not a database, not at all").unwrap();
    host.locate().await;
    let store = &host.store;
    for operation in ["a", "new"] {
        let refused = [
            store
                .admit_agent_operation(key.0, key.1, operation, key.3)
                .await
                .unwrap_err(),
            store
                .agent_operation_receipt(key.0, key.1, operation)
                .await
                .unwrap_err(),
            store.superagent_activity(key.0, &START).await.unwrap_err(),
        ];
        for error in refused {
            assert!(error.is::<crate::store::LedgerUnavailable>(), "{error:#}");
        }
    }
    // Missing for a moment is not lost either.
    std::fs::remove_file(&path).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let missing = store.agent_operation_receipt(key.0, key.1, key.2).await;
    assert!(missing.unwrap_err().is::<crate::store::LedgerUnavailable>());

    std::fs::write(&path, file).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let read = store.agent_operation_receipt(key.0, key.1, key.2).await;
    assert_eq!(read.unwrap(), Some(None));
    let ledger = host.ledger();
    store.connect_receipts(&ledger).await.unwrap();
    let again = store
        .admit_agent_operation(key.0, key.1, key.2, key.3)
        .await;
    assert_eq!(again.unwrap(), known);
    let new = store
        .admit_agent_operation(key.0, key.1, "new", key.3)
        .await;
    assert_eq!(new.unwrap(), Admission::New);
}

/// The list of supervisions still has those of deleted sessions.
#[tokio::test]
async fn supervisions_of_deleted_sessions_stay_in_the_list() {
    let host = Host::new(None).await;
    for (at, (session, operation)) in [
        ("one", "sa-a"),
        ("gone", "sa-b"),
        ("trash", "sa-c"),
        ("gone", "other"),
        ("away", "sa-d"),
    ]
    .into_iter()
    .enumerate()
    {
        let at = i64::try_from(at).unwrap();
        host.store
            .admit_agent_operation_at("owner", session, operation, "h", at)
            .await
            .unwrap();
    }
    let before = host.store.superagent_activity("owner", &START).await;
    let before = before.unwrap();
    assert_eq!(before.len(), 4);
    let ledger = host.ledger();
    host.move_there(&ledger).await.unwrap();
    // Its row in the main Store is an old copy, and is not shown twice.
    host.store
        .execute_for_test("DELETE FROM sessions WHERE id='one'")
        .await
        .unwrap();
    let after = host.store.superagent_activity("owner", &START).await;
    assert_eq!(after.unwrap(), before);
}
