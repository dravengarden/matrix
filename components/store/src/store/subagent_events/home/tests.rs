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
        for table in TABLES {
            let values = match table {
                "subagent_events" => "'a','new',1,1,'e',1,'{}',1",
                "session_worker_task_observations" => "'a','new','k','o',1,1,'[]',0",
                _ => panic!("missing write fixture for {table}"),
            };
            for change in [
                format!("INSERT INTO {table} VALUES({values})"),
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
    if let Ok(expected) = std::fs::read_to_string(dir.join("keep")) {
        host.keep_main(&expected).await.unwrap();
        return;
    }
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
            let rows = host.read().await.unwrap().unwrap_or(original);
            drop(host);
            kill_child(dir.path(), point);
            let host = Host::open(dir.path()).await;
            if matches!(
                point,
                "after the mark"
                    | "before the ledger commit"
                    | "between ledger rows and mark"
                    | "after the ledger commit"
            ) {
                host.fenced(true);
                for delete in [
                    "DELETE FROM sessions WHERE id='a'",
                    "DELETE FROM subagent_events WHERE session_id='a'",
                    "DELETE FROM session_worker_task_observations WHERE session_id='a'",
                ] {
                    let tx = host.db.unchecked_transaction().unwrap();
                    assert!(tx.execute(delete, []).is_err(), "{point}: {delete}");
                }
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

#[tokio::test]
async fn restored_parent_requires_an_explicit_recorded_generation_choice() {
    use crate::store::preferences::faults::failing_at;
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    let file = dir.path().join("older.sqlite");
    host.db
        .execute("VACUUM INTO ?", [file.to_str().unwrap()])
        .unwrap();
    let old = open_store(&file).await;
    host.db
        .execute(
            "UPDATE subagent_events SET ts_ms=123 WHERE session_id='a'",
            [],
        )
        .unwrap();
    host.transfer(Home).await;
    let generation = host
        .store
        .observation_home_generation(&host.ledger, "a")
        .await
        .unwrap();
    host.transfer(Main).await;
    host.transfer(Home).await;
    let chosen = old
        .observation_home_generation(&host.ledger, "a")
        .await
        .unwrap();
    let read = || old.observation_snapshot(&host.ledger, "a");
    let choose = || old.accept_observation_home(&host.ledger, "a", &chosen);
    assert!(read().await.is_err());
    assert!(
        old.accept_observation_home(&host.ledger, "a", &generation)
            .await
            .is_err()
    );
    assert!(
        old.accept_observation_home(&host.ledger, "b", &chosen)
            .await
            .is_err()
    );
    assert!(
        failing_at("after recording observation decision", choose())
            .await
            .is_err()
    );
    assert!(read().await.is_err());
    assert_eq!(old.mark(&decision_key("a")).await.unwrap(), None);
    choose().await.unwrap();
    let record = old.mark(&decision_key("a")).await.unwrap().unwrap();
    let decision: serde_json::Value = serde_json::from_str(&record).unwrap();
    assert_eq!(decision["chosen"], format!("home:{chosen}"));
    assert!(decision["previous"].is_null());
    assert!(decision["at_ms"].as_i64().unwrap() > 0);
    assert_eq!(read().await.unwrap(), host.read().await.unwrap());
    choose().await.unwrap();
    assert_eq!(old.mark(&decision_key("a")).await.unwrap(), Some(record));
    let restored = Connection::open(file).unwrap();
    assert!(
        restored
            .execute(
                "UPDATE subagent_events SET ts_ms=0 WHERE session_id='a'",
                []
            )
            .is_err()
    );
    assert_eq!(
        restored
            .execute(
                "UPDATE subagent_events SET ts_ms=0 WHERE session_id='b'",
                []
            )
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn recorded_main_choice_only_resumes_with_the_exact_store_mark() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    host.transfer(Home).await;
    let older = dir.path().join("older.sqlite");
    host.db
        .execute("VACUUM INTO ?", [older.to_str().unwrap()])
        .unwrap();
    host.transfer(Main).await;
    host.transfer(Home).await;
    let previous = host.store.mark(&key("a")).await.unwrap().unwrap();
    let chosen = format!("main:{}", uuid::Uuid::new_v4().simple());
    let decision =
        serde_json::json!({"previous":previous,"ledger":null,"chosen":chosen,"at_ms":123});
    // The ledger committed a choice. A different restored Store must not
    // inherit it, even when it has identical observations for this parent.
    host.ledger
        .core::<Observations, _>(WriteClass::Control, move |tx| {
            clear_rows(tx, "a")?;
            tx.execute(
                "UPDATE core_observations_moved SET mark=? WHERE session_id='a'",
                [&chosen],
            )?;
            tx.execute(
                "INSERT INTO core_observations_pending VALUES('a',?)",
                [format!("keep:{decision}")],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let other = open_store(&older).await;
    assert!(other.observation_snapshot(&host.ledger, "a").await.is_err());
    assert_eq!(other.mark(&decision_key("a")).await.unwrap(), None);
    assert_eq!(host.read().await.unwrap(), None);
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
    async fn keep_main(&self, expected: &str) -> Result<()> {
        self.store
            .keep_observation_main(&self.ledger, &self.floor, "a", expected, &[OBSERVATIONS])
            .await
    }

    async fn main_mark(&self) -> String {
        self.store
            .observation_main_mark("a")
            .await
            .unwrap()
            .unwrap()
    }

    async fn restored_ledger(dir: &Path, moved: bool) -> (Self, Option<String>) {
        let host = Self::new(dir).await;
        let prior = if moved {
            host.transfer(Home).await;
            Some(host.main_mark().await)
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

    async fn assert_chosen(&self, previous: &str, prior: Option<String>, rows: Rows) {
        assert_eq!(self.read().await.unwrap(), None);
        assert_eq!(self.main().await, rows);
        self.fenced(false);
        let chosen = self.main_mark().await;
        assert!(chosen.starts_with("main:"));
        assert_ne!(generation(&chosen).unwrap(), generation(previous).unwrap());
        let record = self.store.mark(&decision_key("a")).await.unwrap().unwrap();
        let decision: serde_json::Value = serde_json::from_str(&record).unwrap();
        assert_eq!(decision["previous"], previous);
        assert_eq!(decision["ledger"], serde_json::json!(prior));
        assert_eq!(decision["chosen"], chosen);
        assert_eq!(
            witness(&self.ledger, "a").await.unwrap(),
            Witness {
                owner: Some(chosen),
                pending: None
            }
        );
        assert_eq!(
            self.ledger.read(|db| Rows::home(db, "a")).unwrap(),
            Rows::default()
        );
        self.keep_main(previous).await.unwrap();
        assert_eq!(
            self.store.mark(&decision_key("a")).await.unwrap(),
            Some(record)
        );
        self.transfer(Home).await;
        assert_eq!(self.read().await.unwrap(), Some(rows));
    }
}

#[tokio::test]
async fn explicit_main_choice_after_restoring_a_pre_move_or_older_home() {
    for moved in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (host, prior) = Host::restored_ledger(dir.path(), moved).await;
        let rows = host.main().await;
        let previous = host.main_mark().await;
        assert!(host.read().await.is_err());
        assert!(
            host.store
                .accept_observation_main(&host.ledger, &host.floor, "a", &previous)
                .await
                .is_err()
        );
        let wrong = format!("home:{}", uuid::Uuid::new_v4().simple());
        assert!(host.keep_main(&wrong).await.is_err());
        assert_eq!(host.main_mark().await, previous);
        assert_eq!(witness(&host.ledger, "a").await.unwrap().owner, prior);
        assert_eq!(host.store.mark(&decision_key("a")).await.unwrap(), None);
        host.keep_main(&previous).await.unwrap();
        host.assert_chosen(&previous, prior, rows).await;
    }
}

#[tokio::test]
async fn killed_main_choice_resumes_on_read_or_confirmed_purge() {
    for purged in [false, true] {
        for point in [
            "after keeping Main in ledger",
            "after keeping Main in Store",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (host, prior) = Host::restored_ledger(dir.path(), purged).await;
            let previous = host.main_mark().await;
            let rows = host.main().await;
            if purged {
                host.db
                    .execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a'")
                    .unwrap();
                assert!(
                    host.store
                        .forget_purged_observations(&host.ledger, "a")
                        .await
                        .is_err()
                );
            }
            std::fs::write(dir.path().join("keep"), &previous).unwrap();
            drop(host);
            kill_child(dir.path(), point);
            let host = Host::open(dir.path()).await;
            if purged {
                host.store
                    .forget_purged_observations(&host.ledger, "a")
                    .await
                    .unwrap();
                assert_eq!(host.main().await, Rows::default());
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
            } else {
                host.assert_chosen(&previous, prior, rows).await;
            }
        }
    }
}
