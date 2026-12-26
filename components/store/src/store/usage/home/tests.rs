use std::os::unix::process::ExitStatusExt as _;

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{
        agents::home::restored::Keep,
        preferences::faults::{KILL_AT, failing_at},
        usage::validation_tests::event,
    },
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
        self.seed_main().await;
        self.machines().await;
    }

    async fn machines(&self) {
        self.store
            .move_machines(
                &self.dir.join("home"),
                &self.ledger,
                &self.dir.join("floor"),
            )
            .await
            .unwrap();
    }

    async fn seed_main(&self) {
        let db = self.main();
        db.execute_batch(
            "INSERT INTO machines(id,display_name,connection_mode,platform,architecture,connection_epoch,public_key)
            VALUES('sample','Sample','outbound_wss','linux','test','current','test-key')",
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
        let point = if target == DomainPlace::Home {
            "after the mark"
        } else {
            "after the main commit"
        };
        let path = self.dir.join("main.sqlite");
        crate::store::preferences::faults::meanwhile_at(
            point,
            move || {
                let db = Connection::open(&path).unwrap();
                for table in TABLES {
                    // An empty table fires no row trigger.
                    let count: i64 = db
                        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                            row.get(0)
                        })
                        .unwrap();
                    if count > 0 {
                        let error = db.execute(&format!("DELETE FROM {table}"), []).unwrap_err();
                        assert!(error.to_string().contains("are moving"), "{error}");
                    }
                }
            },
            self.start(),
        )
        .await;
        assert_eq!(self.store.usage_place().await, target);
        assert_eq!(self.store.usage_asked().await.unwrap(), None);
    }

    async fn start(&self) {
        self.store.moved.write_usage();
        self.store
            .start_usage(
                Some(&self.dir.join("home")),
                Some(&self.ledger),
                Some(&self.dir.join("floor")),
            )
            .await;
    }

    async fn choose(&self, side: Keep, accept: &str) -> Result<()> {
        self.store
            .settle_usage(
                &self.dir.join("home"),
                &self.ledger,
                Some(&self.dir.join("floor")),
                side,
                accept,
            )
            .await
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
            format!("UPDATE {table} SET machine_id='sample'"),
            format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table}"),
        ] {
            let error = start.main().execute(&change, []).unwrap_err();
            assert!(error.to_string().contains("have moved"), "{error}");
        }
    }
    let refused = start
        .ledger
        .core::<MachineTables, _>(WriteClass::Control, |tx| {
            tx.execute("DELETE FROM core_machines_moved", [])?;
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("return usage before Machines"));
    store
        .set_usage_execution_machine("account", Some("sample"))
        .await
        .unwrap();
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
    store.revoke_machine("sample").await.unwrap();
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
    assert!(Usage::read_main(store).await.unwrap().events.is_empty());
    assert!(start.ledger.read(Usage::read).unwrap().events.is_empty());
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
    if let Ok(choice) = std::fs::read_to_string(start.dir.join("choice")) {
        let (side, accept) = choice.split_once(' ').unwrap();
        let keep = if side == "home" {
            Keep::Home
        } else {
            Keep::Main
        };
        start.start().await;
        start.choose(keep, accept).await.unwrap();
    } else if start.dir.join("back").exists() {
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
            kill(root, point);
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

fn kill(root: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, root)
        .env(KILL_AT, point)
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

#[tokio::test]
async fn usage_start_is_local_and_rechecks_machines() {
    let dir = tempfile::tempdir().unwrap();
    let start = Start::new(dir.path()).await;
    start.seed_main().await;
    let store = &start.store;
    let floor = dir.path().join("floor");
    store.start_usage(None, None, Some(&floor)).await;
    assert_eq!(store.usage_place().await, DomainPlace::Main);
    start.start().await;
    assert!(
        store
            .ask_usage(DomainPlace::Home, Some(&floor))
            .await
            .unwrap_err()
            .to_string()
            .contains("Machines")
    );
    // Even a request that was accepted on another start cannot bypass this check.
    store
        .set_mark(moving::ASKED, Some("\"home\""))
        .await
        .unwrap();
    start.start().await;
    assert_eq!(store.usage_place().await, DomainPlace::Main);
    assert_eq!(store.usage_asked().await.unwrap(), None);
    assert_eq!(
        store.usage_execution_machines().await.unwrap()["account"],
        "sample"
    );

    start.machines().await;
    store
        .ask_usage(DomainPlace::Home, Some(&floor))
        .await
        .unwrap();
    failing_at("after the mark", start.start()).await;
    assert_eq!(store.usage_place().await, DomainPlace::Main);
    assert_eq!(store.usage_asked().await.unwrap(), None);
    assert!(store.usage_execution_machines().await.is_ok());
    start.there().await;
    store.start_usage(None, None, Some(&floor)).await;
    assert_eq!(store.usage_place().await, DomainPlace::Lost);
    assert!(store.usage_execution_machines().await.is_err());
    start.start().await;
    assert_eq!(store.usage_place().await, DomainPlace::Home);
    start.back().await;
    store.start_usage(None, None, Some(&floor)).await;
    assert_eq!(store.usage_place().await, DomainPlace::Lost);
}

#[tokio::test]
async fn retention_expires_old_main_rows_and_return_keeps_recent_events() {
    let dir = tempfile::tempdir().unwrap();
    let start = Start::new(dir.path()).await;
    start.seed().await;
    start
        .main()
        .execute(&format!("UPDATE {EVENTS} SET received_at_ms=1"), [])
        .unwrap();
    let mut next = event();
    next.sequence = 2;
    start
        .store
        .ingest_provider_usage("sample", &next.producer_id, std::slice::from_ref(&next))
        .await
        .unwrap();
    start.there().await;
    assert_eq!(start.store.purge_provider_usage(30).await.unwrap(), 1);
    let current = start.ledger.read(Usage::read).unwrap();
    assert_eq!(current.events.len(), 1);
    assert_eq!(current.events[0]["sequence"], 2);
    assert!(current == Usage::read_main(&start.store).await.unwrap());
    start.back().await;
    assert!(current == Usage::read_main(&start.store).await.unwrap());
    start
        .ledger
        .core::<MachineTables, _>(WriteClass::Control, |tx| {
            tx.execute("DELETE FROM core_machines_moved", [])?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn restore_pair(root: &Path, keep: Keep) -> String {
    let old = if keep == Keep::Home {
        "main.sqlite"
    } else {
        "home/home.sqlite3"
    };
    let snapshot = root.join("snapshot");
    {
        let start = Start::new(root).await;
        start.seed().await;
        Connection::open(root.join(old))
            .unwrap()
            .execute("VACUUM INTO ?", [snapshot.to_str().unwrap()])
            .unwrap();
        start.there().await;
        start
            .store
            .set_usage_execution_machine("account", None)
            .await
            .unwrap();
        if keep == Keep::Main {
            start.back().await;
            start.there().await;
        }
    }
    for suffix in ["-wal", "-shm"] {
        let file = root.join(format!("{old}{suffix}"));
        if file.exists() {
            std::fs::remove_file(file).unwrap();
        }
    }
    std::fs::copy(snapshot, root.join(old)).unwrap();
    let restored = Start::new(root).await;
    restored.start().await;
    let store = &restored.store;
    assert_eq!(store.usage_place().await, DomainPlace::Lost);
    assert!(store.usage_execution_machines().await.is_err());
    let first = event();
    assert!(
        store
            .ingest_provider_usage_for_epoch(
                "sample",
                "current",
                &first.producer_id,
                std::slice::from_ref(&first)
            )
            .await
            .is_err()
    );
    assert!(restored.choose(keep, "stale").await.is_err());
    let shown = store
        .usage_difference(&restored.ledger)
        .await
        .unwrap()
        .unwrap();
    let accept = shown["accept"].as_str().unwrap().to_owned();
    if keep == Keep::Main {
        assert!(restored.choose(Keep::Home, &accept).await.is_err());
    }
    accept
}

#[tokio::test(flavor = "multi_thread")]
async fn restored_usage_requires_the_exact_choice_even_across_kills() {
    for (keep, side, place) in [
        (Keep::Main, "main", DomainPlace::Main),
        (Keep::Home, "home", DomainPlace::Home),
    ] {
        let mut points = vec!["before usage choice commit", "after usage choice commit"];
        if keep == Keep::Main {
            points.push("usage choice in ledger");
        }
        for point in points {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let accept = restore_pair(root, keep).await;
            std::fs::write(root.join("choice"), format!("{side} {accept}")).unwrap();
            kill(root, point);
            let next = Start::new(root).await;
            next.start().await;
            if point != "after usage choice commit" {
                assert_eq!(next.store.usage_place().await, DomainPlace::Lost);
            }
            next.choose(keep, &accept).await.unwrap();
            assert_eq!(next.locate().await, place);
            assert!(
                next.store
                    .usage_execution_machines()
                    .await
                    .unwrap()
                    .is_empty()
            );
            if place == DomainPlace::Home {
                next.back().await;
            }
            next.there().await;
            next.back().await;
            assert_eq!(Usage::read_main(&next.store).await.unwrap().events.len(), 1);
        }
    }
}
