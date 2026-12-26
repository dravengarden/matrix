use std::os::unix::process::ExitStatusExt as _;

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{preferences::faults::KILL_AT, usage::validation_tests::event},
};

async fn open(dir: &Path, name: &str) -> Store {
    let url = format!("sqlite://{}/{name}?mode=rwc", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

struct Start<'a> {
    dir: &'a Path,
    store: Store,
    ledger: Ledger,
}

impl<'a> Start<'a> {
    async fn new(dir: &'a Path) -> Self {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            dir.join("floor"),
            format!(r#"{{"schema":1,"readerSchema":{}}}"#, Usage::FORMAT),
        )
        .unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
        let store = open(dir, "main.sqlite").await;
        Self {
            dir,
            store,
            ledger: Ledger::start(writer),
        }
    }

    async fn seed(&self) {
        let db = self.main();
        db.execute_batch(
            "INSERT INTO machines(id,display_name,connection_mode,platform,architecture)
            VALUES('sample','Sample','outbound_wss','linux','test')",
        )
        .unwrap();
        self.store
            .set_usage_execution_machine("account", Some("sample"))
            .await
            .unwrap();
        let first = event();
        self.store
            .ingest_provider_usage("sample", &first.producer_id, std::slice::from_ref(&first))
            .await
            .unwrap();
    }

    fn main(&self) -> Connection {
        Connection::open(self.dir.join("main.sqlite")).unwrap()
    }

    async fn request(&self, target: DomainPlace) {
        self.store.moved.write_usage();
        let floor = self.dir.join("floor");
        self.locate().await;
        self.store.ask_usage(target, Some(&floor)).await.unwrap();
        self.store
            .start_usage(&self.dir.join("home"), &self.ledger, Some(&floor))
            .await
            .unwrap();
        assert_eq!(self.store.usage_place().await, target);
        assert_eq!(self.store.usage_asked().await.unwrap(), None);
    }

    async fn there(&self) {
        self.request(DomainPlace::Home).await;
    }

    async fn back(&self) {
        self.request(DomainPlace::Main).await;
    }

    async fn locate(&self) -> DomainPlace {
        self.store
            .locate_usage(&self.dir.join("home"), &self.ledger)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn usage_round_trip_and_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let start = Start::new(dir.path()).await;
    start.seed().await;
    let store = &start.store;
    assert!(
        store
            .ask_usage(DomainPlace::Home, Some(&start.dir.join("floor")))
            .await
            .is_err()
    );
    let original = Usage::read_main(store).await.unwrap();
    start.there().await;
    assert!(original == start.ledger.read(Usage::read).unwrap());
    for table in TABLES {
        for change in [
            format!("DELETE FROM {table}"),
            format!("UPDATE {table} SET machine_id='sample'"),
            format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table}"),
        ] {
            let error = start.main().execute(&change, []).unwrap_err();
            assert!(error.to_string().contains("have moved"), "{error}");
        }
    }
    // The Machine reader lands independently.
    start.ledger.core::<Usage,_>(WriteClass::Control,|tx| {
        tx.execute_batch("CREATE TABLE core_machines_rows(id TEXT,connection_epoch TEXT,revoked_at_ms INTEGER);
        INSERT INTO core_machines_rows VALUES('sample','current',NULL)")?;
        Ok(())
    }).await.unwrap();
    let mut second = event();
    second.sequence = 2;
    second.schema_version = 4;
    second.search_requests = Some(3);
    let producer = second.producer_id.clone();
    for (epoch, answer) in [("old", None), ("current", Some(2)), ("current", Some(2))] {
        assert_eq!(
            store
                .ingest_provider_usage_for_epoch(
                    "sample",
                    epoch,
                    &producer,
                    std::slice::from_ref(&second)
                )
                .await
                .unwrap(),
            answer
        );
    }
    let mut invalid = second.clone();
    invalid.status = 0;
    let mut third = second.clone();
    third.sequence = 3;
    assert!(
        store
            .ingest_provider_usage_for_epoch("sample", "current", &producer, &[third, invalid])
            .await
            .is_err()
    );
    start
        .ledger
        .core::<Usage, _>(WriteClass::Control, |db| {
            db.execute("UPDATE core_machines_rows SET revoked_at_ms=1", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .ingest_provider_usage_for_epoch("sample", "current", &producer, &[second])
            .await
            .unwrap(),
        None
    );
    let requests = store
        .usage_requests(("sample", &producer), 0, 10)
        .await
        .unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].sequence, 2);
    store
        .provider_usage_summary("deepseek", 30, 30)
        .await
        .unwrap();
    store
        .set_usage_execution_machine("account", None)
        .await
        .unwrap();
    let expected = start.ledger.read(Usage::read).unwrap();
    assert_eq!(expected.producers[0]["last_sequence"], 2);
    assert_eq!(expected.events[1]["search_requests"], 3);
    assert!(expected.execution.is_empty());
    start.back().await;
    assert!(expected == Usage::read_main(store).await.unwrap());
    start.there().await;
    assert_eq!(store.purge_provider_usage(-1).await.unwrap(), 2);
    start.back().await;
    let rows = Usage::read_main(store).await.unwrap();
    assert!(rows.events.is_empty());
    assert_eq!(rows.producers, expected.producers);
}

#[tokio::test]
async fn older_main_cannot_answer_even_after_return() {
    let dir = tempfile::tempdir().unwrap();
    let start = Start::new(dir.path()).await;
    start.seed().await;
    start
        .main()
        .execute("VACUUM INTO ?", [dir.path().join("old").to_str().unwrap()])
        .unwrap();
    start.there().await;
    let old = open(dir.path(), "old").await;
    for place in [DomainPlace::Home, DomainPlace::Main] {
        assert_eq!(start.locate().await, place);
        assert!(
            old.locate_usage(&start.dir.join("home"), &start.ledger)
                .await
                .is_err()
        );
        assert!(old.usage_execution_machines().await.is_err());
        if place == DomainPlace::Home {
            start.back().await;
        }
    }
    start.there().await;
    start.back().await;
    start
        .store
        .set_moved_mark::<Usage>(Some("moving:other"))
        .await
        .unwrap();
    assert!(
        start
            .store
            .locate_usage(&start.dir.join("home"), &start.ledger)
            .await
            .is_err()
    );
}

const DIR: &str = "MATRIX_TEST_USAGE_DIR";

#[tokio::test]
#[ignore = "child of killed_moves"]
async fn child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let start = Start::new(Path::new(&dir)).await;
    if start.dir.join("back").exists() {
        start.back().await;
    } else {
        start.there().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_moves() {
    for back in [false, true] {
        let before = if back {
            vec!["before the main commit", "after the main commit"]
        } else {
            vec![
                "before the mark",
                "between the first marks",
                "after the mark",
            ]
        };
        for point in before.into_iter().chain([
            "before the ledger commit",
            "after the ledger commit",
            "before the end is noted",
            "between the last marks",
            "after the end is noted",
        ]) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            {
                let start = Start::new(root).await;
                start.seed().await;
                if back {
                    start.there().await;
                    start
                        .store
                        .set_usage_execution_machine("account", None)
                        .await
                        .unwrap();
                    std::fs::write(root.join("back"), "").unwrap();
                }
            }
            let (_, module) = module_path!().split_once("::").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, root)
                .env(KILL_AT, point)
                .status()
                .unwrap();
            assert_eq!(status.signal(), Some(9), "{point}: {status}");
            let start = Start::new(root).await;
            let committed = matches!(
                point,
                "after the ledger commit"
                    | "before the end is noted"
                    | "between the last marks"
                    | "after the end is noted"
            );
            let place = if committed == back {
                DomainPlace::Main
            } else {
                DomainPlace::Home
            };
            assert_eq!(start.locate().await, place, "{back}: {point}");
            assert_eq!(
                start
                    .store
                    .usage_execution_machines()
                    .await
                    .unwrap()
                    .is_empty(),
                back
            );
            assert!(
                start
                    .store
                    .next_usage_producer(("", ""))
                    .await
                    .unwrap()
                    .is_some()
            );
        }
    }
}
