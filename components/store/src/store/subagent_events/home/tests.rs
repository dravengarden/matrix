use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

use super::{Destination::*, *};
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{fixtures::session, preferences::faults::KILL_AT},
};

struct Host {
    floor: PathBuf,
    store: Store,
    ledger: Ledger,
    db: Connection,
}

async fn open_store(file: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let store = Store::connect(&url, file.with_extension("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
}

impl Host {
    async fn open(dir: &Path) -> Self {
        Self::start(dir, Startup::Live).await
    }

    async fn start(dir: &Path, startup: Startup) -> Self {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let file = dir.join("main.sqlite");
        let store = open_store(&file).await;
        let writer = HomeWriter::open(
            &home,
            10,
            1024,
            startup,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )
        .unwrap();
        let floor = dir.join("floor");
        std::fs::write(
            &floor,
            format!(r#"{{"schema":1,"readerSchema":{OBSERVATIONS}}}"#),
        )
        .unwrap();
        Self {
            floor,
            store,
            ledger: Ledger::start(writer),
            db: Connection::open(file).unwrap(),
        }
    }

    async fn new(dir: &Path) -> Self {
        let host = Self::open(dir).await;
        for id in ["a", "b"] {
            host.store.insert_session(&session(id)).await.unwrap();
        }
        host.db
            .execute_batch(
                "INSERT INTO subagent_events VALUES
            ('a','child',2,30,'epoch',43,'[ 3 ]',2),
            ('a','child',1,20,'epoch',42,'{}',1),
            ('b','other',1,1,'other',1,'{}',1);
            INSERT INTO session_worker_task_observations VALUES
            ('a','worker','kind','owner',11,4,'[]',0),
            ('a','old','kind','owner',9,3,'[ ]',1),
            ('b','other','kind','owner',1,1,'[]',0);",
            )
            .unwrap();
        host
    }

    async fn transfer(&self, to: Destination) {
        self.store
            .transfer_observations(&self.ledger, &self.floor, "a", to, &[OBSERVATIONS])
            .await
            .unwrap();
    }

    async fn read(&self) -> Result<Option<Rows>> {
        self.store.observation_snapshot(&self.ledger, "a").await
    }

    async fn main(&self) -> Rows {
        let mut db = sql::acquire(self.store.observation_pool().unwrap())
            .await
            .unwrap();
        Rows::main(&mut db, "a").await.unwrap()
    }

    fn fenced(&self, fenced: bool) {
        let fixtures = [
            ("subagent_events", "'a','new',1,1,'e',1,'{}',1"),
            (
                "session_worker_task_observations",
                "'a','new','k','o',1,1,'[]',0",
            ),
        ];
        assert_eq!(fixtures.map(|(table, _)| table), TABLES);
        for (table, values) in fixtures {
            for change in [
                format!("INSERT INTO {table} VALUES({values})"),
                format!("UPDATE {table} SET session_id='a' WHERE session_id='a'"),
                format!("UPDATE {table} SET session_id='b' WHERE session_id='a'"),
                format!("UPDATE {table} SET session_id='a' WHERE session_id='b'"),
                format!("DELETE FROM {table} WHERE session_id='a'"),
            ] {
                let tx = self.db.unchecked_transaction().unwrap();
                let result = tx.execute(&change, []);
                if fenced {
                    assert!(
                        result.is_err_and(|e| e.to_string().contains("observations have moved")),
                        "{change}"
                    );
                } else {
                    assert!(result.unwrap() > 0, "{change}");
                }
            }
            let tx = self.db.unchecked_transaction().unwrap();
            assert_eq!(
                tx.execute(&format!("DELETE FROM {table} WHERE session_id='b'"), [])
                    .unwrap(),
                1
            );
        }
    }
}

#[tokio::test]
async fn observations_round_trip_and_fence_only_the_parent() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    assert!(
        host.store
            .move_observations(&host.ledger, &host.floor, "a", Home)
            .await
            .is_err()
    );
    host.fenced(false);
    let rows = host.main().await;
    host.transfer(Home).await;
    host.transfer(Home).await;
    assert_eq!(host.read().await.unwrap(), Some(rows));
    host.fenced(true);
    host.ledger
        .core::<Observations, _>(WriteClass::Control, |tx| {
            tx.execute("UPDATE core_observations_tasks SET source_rev=99", [])?;
            tx.execute("DELETE FROM core_observations_events WHERE seq=2", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let updated = host.read().await.unwrap().unwrap();
    host.transfer(Main).await;
    host.fenced(false);
    assert_eq!(host.main().await, updated);
    assert_eq!(host.read().await.unwrap(), None);
    host.transfer(Home).await;
    assert_eq!(host.read().await.unwrap(), Some(updated));
}

#[tokio::test]
async fn older_store_refused_even_after_return_of_empty_observations() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    for table in TABLES {
        host.db
            .execute(&format!("DELETE FROM {table} WHERE session_id='a'"), [])
            .unwrap();
    }
    for n in 0..2 {
        let file = dir.path().join(format!("old{n}.sqlite"));
        host.db
            .execute("VACUUM INTO ?", [file.to_str().unwrap()])
            .unwrap();
        let old = open_store(&file).await;
        host.transfer(Home).await;
        assert_eq!(host.read().await.unwrap(), Some(Rows::default()));
        assert!(old.observation_snapshot(&host.ledger, "a").await.is_err());
        host.transfer(Main).await;
        assert!(old.observation_snapshot(&host.ledger, "a").await.is_err());
    }
}

const DIR: &str = "MATRIX_TEST_OBSERVATIONS";

#[tokio::test]
#[ignore = "killed by the crash test"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
    let host = Host::open(&dir).await;
    host.transfer(if dir.join("back").exists() {
        Main
    } else {
        Home
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_at_each_observation_commit_boundary() {
    for back in [false, true] {
        for point in [
            "after fences",
            "inside preparation",
            "before the mark",
            "inside main commit",
            "after restoring rows",
            "after the mark",
            "before the ledger commit",
            "between ledger rows and mark",
            "after the ledger commit",
            "after releasing the fence",
            "after clearing preparation",
        ] {
            if !back && point == "after restoring rows" {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let host = Host::new(dir.path()).await;
            let original = host.main().await;
            if back {
                host.transfer(Home).await;
                host.ledger
                    .core::<Observations, _>(WriteClass::Control, |tx| {
                        tx.execute("UPDATE core_observations_tasks SET source_rev=77", [])?;
                        tx.execute("UPDATE core_observations_events SET ts_ms=91", [])?;
                        Ok(())
                    })
                    .await
                    .unwrap();
                std::fs::write(dir.path().join("back"), "").unwrap();
            }
            if back && point == "after fences" {
                // A return must install its own guards even on an older Store.
                for name in trigger_names() {
                    host.db
                        .execute(&format!("DROP TRIGGER {name}"), [])
                        .unwrap();
                }
            }
            let rows = host.read().await.unwrap().unwrap_or(original);
            drop(host);
            kill_child(dir.path(), point);
            let host = Host::open(dir.path()).await;
            if point == "after fences" {
                for name in trigger_names() {
                    let exists: bool = host.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name=?)",
                        [&name], |r| r.get(0),
                    ).unwrap();
                    assert!(exists, "missing {name} before the mark");
                }
                assert_eq!(host.store.mark(&key("a")).await.unwrap().is_some(), back);
            }
            if matches!(
                point,
                "after the mark"
                    | "before the ledger commit"
                    | "between ledger rows and mark"
                    | "after the ledger commit"
            ) {
                host.fenced(true);
                assert!(
                    host.db
                        .execute("DELETE FROM sessions WHERE id='a'", [])
                        .is_err()
                );
                let other = tempfile::tempdir().unwrap();
                let foreign = Host::open(other.path()).await;
                assert!(
                    host.store
                        .observation_snapshot(&foreign.ledger, "a")
                        .await
                        .is_err()
                );
            }
            let committed = matches!(
                point,
                "after the ledger commit"
                    | "after releasing the fence"
                    | "after clearing preparation"
            );
            let home = committed != back;
            let snapshot = host.read().await.unwrap();
            assert_eq!(snapshot.as_ref(), home.then_some(&rows), "{point}");
            host.fenced(home);
            if !home {
                assert_eq!(host.main().await, rows);
            }
            let to = if back { Main } else { Home };
            host.transfer(to).await;
            host.transfer(to).await;
            assert_eq!(
                host.read().await.unwrap().as_ref(),
                (!back).then_some(&rows)
            );
            if back {
                assert_eq!(host.main().await, rows);
                assert_eq!(
                    host.ledger.read(|db| Rows::home(db, "a")).unwrap(),
                    Rows::default()
                );
            }
            assert!(witness(&host.ledger, "a").await.unwrap().pending.is_none());
        }
    }
}

#[tokio::test]
async fn purge_needs_a_receipt_and_retries_after_either_commit() {
    use crate::store::preferences::faults::failing_at;
    for point in ["after observation purge", "after purge mark removal"] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new(dir.path()).await;
        host.transfer(Home).await;
        let purge = || host.store.forget_purged_observations(&host.ledger, "a");
        assert!(purge().await.is_err());
        host.db
            .execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a'")
            .unwrap();
        assert_eq!(host.main().await, Rows::default());
        let at: i64 = host
            .db
            .query_row(
                "DELETE FROM session_purges WHERE session_id='a' RETURNING purged_at_ms",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(purge().await.is_err());
        assert_ne!(
            host.ledger.read(|db| Rows::home(db, "a")).unwrap(),
            Rows::default()
        );
        host.db
            .execute("INSERT INTO session_purges VALUES('a',?)", [at])
            .unwrap();
        assert!(failing_at(point, purge()).await.is_err());
        purge().await.unwrap();
        purge().await.unwrap();
        assert_eq!(host.store.mark(&key("a")).await.unwrap(), None);
        assert_eq!(
            witness(&host.ledger, "a").await.unwrap(),
            Witness {
                owner: None,
                pending: None
            }
        );
        assert_eq!(
            host.ledger.read(|db| Rows::home(db, "a")).unwrap(),
            Rows::default()
        );
    }
}

fn trigger_names() -> impl Iterator<Item = String> {
    TABLES.into_iter().flat_map(|table| {
        ["insert", "update", "delete"].map(move |change| format!("{table}_observations_{change}"))
    })
}

fn kill_child(dir: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

impl Host {
    async fn restored_ledger(dir: &Path, moved: bool) -> (Self, Option<String>) {
        let host = Self::new(dir).await;
        let prior = if moved {
            host.transfer(Home).await;
            host.store.mark(&key("a")).await.unwrap()
        } else {
            None
        };
        let backup = dir.join("backup");
        std::fs::create_dir(&backup).unwrap();
        host.ledger
            .backup()
            .unwrap()
            .vacuum_into(&backup.join("home.sqlite3"))
            .unwrap();
        if moved {
            host.transfer(Main).await;
        }
        host.db
            .execute(
                "UPDATE subagent_events SET ts_ms=101 WHERE session_id='a'",
                [],
            )
            .unwrap();
        host.transfer(Home).await;
        drop(host);
        std::fs::rename(dir.join("home"), dir.join("current")).unwrap();
        std::fs::rename(backup, dir.join("home")).unwrap();
        (
            Self::start(dir, Startup::Restore { epoch_floor: 10 }).await,
            prior,
        )
    }
}

#[tokio::test]
async fn restored_ledger_mismatch_waits_for_shared_settlement() {
    for moved in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (host, prior) = Host::restored_ledger(dir.path(), moved).await;
        let main = host.store.mark(&key("a")).await.unwrap();
        assert!(host.read().await.is_err());
        for to in [Main, Home] {
            assert!(
                host.store
                    .transfer_observations(&host.ledger, &host.floor, "a", to, &[OBSERVATIONS],)
                    .await
                    .is_err()
            );
        }
        host.fenced(true);
        host.db
            .execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a'")
            .unwrap();
        assert!(
            host.store
                .forget_purged_observations(&host.ledger, "a")
                .await
                .is_err()
        );
        assert_eq!(host.store.mark(&key("a")).await.unwrap(), main);
        assert_eq!(witness(&host.ledger, "a").await.unwrap().owner, prior);
    }
}
