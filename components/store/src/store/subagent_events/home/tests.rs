use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

use super::{Destination::*, *};
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    session_rows::SessionTables,
    store::{
        by_session::{
            self,
            choice_tests::{Case, a_session_can_always_be_chosen},
        },
        fixtures::session,
        preferences::faults::KILL_AT,
    },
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
        let ledger = Ledger::start(writer);
        store.connect_by_session(&ledger, &home);
        Self {
            floor,
            store,
            ledger,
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
            .move_one_session::<Observations>("a", to == Home, &self.floor, &[OBSERVATIONS])
            .await
            .unwrap();
    }

    async fn read(&self) -> Result<Option<Rows>> {
        self.store.observation_snapshot("a").await
    }

    async fn main(&self) -> Rows {
        let mut db = sql::acquire(&self.store.sqlite().pool).await.unwrap();
        Rows::main(&mut db, "a").await.unwrap()
    }

    // After return or purge there is no handle. Check that no physical
    // rows remain only after proving the ledger no longer owns the parent.
    fn assert_removed(&self) {
        self.ledger
            .read(|db| {
                let tx = db.unchecked_transaction()?;
                let sessions = by_session::sessions(&tx, Observations::NAME)?;
                assert!(!sessions.iter().any(|id| id == "a"));
                for table in ["core_observations_events", "core_observations_tasks"] {
                    let sql = format!("SELECT count(*) FROM {table} WHERE session_id=?");
                    let left: i64 = tx.query_row(&sql, ["a"], |r| r.get(0))?;
                    assert_eq!(left, 0, "{table}");
                }
                Ok(())
            })
            .unwrap();
    }

    fn fenced(&self, fenced: bool) {
        let fixtures = [
            ("subagent_events", "'a','new',1,1,'e',1,'{}',1"),
            (
                "session_worker_task_observations",
                "'a','new','k','o',1,1,'[]',0",
            ),
        ];
        assert!(
            fixtures
                .iter()
                .map(|(t, _)| t)
                .eq(Observations::MAIN.iter().map(|(t, _)| t))
        );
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
                        result.is_err_and(|e| e
                            .to_string()
                            .contains("observations of this session have moved")),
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
            .move_observations(&host.floor, "a", Home)
            .await
            .is_err()
    );
    host.fenced(false);
    let rows = host.main().await;
    host.transfer(Home).await;
    host.transfer(Home).await;
    assert_eq!(host.read().await.unwrap(), Some(rows));
    host.fenced(true);
    host.store
        .sessions_stay()
        .await
        .side_of::<Observations>("a")
        .await
        .unwrap()
        .unwrap()
        .change(|tx, id| {
            tx.execute(
                "UPDATE core_observations_tasks SET source_rev=99 WHERE session_id=?",
                [id],
            )?;
            tx.execute(
                "DELETE FROM core_observations_events WHERE seq=2 AND session_id=?",
                [id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let updated = host.read().await.unwrap().unwrap();
    // Simulate the same trigger names with stale SQL from another release.
    for (table, _) in Observations::MAIN {
        for change in ["insert", "update", "delete"] {
            let name = format!("{table}_observations_by_session_{change}");
            host.db.execute_batch(&format!("DROP TRIGGER {name}; CREATE TRIGGER {name} BEFORE {change} ON {table} BEGIN SELECT 1; END")).unwrap();
        }
    }
    host.transfer(Main).await;
    host.fenced(false);
    assert_eq!(host.main().await, updated);
    assert_eq!(host.read().await.unwrap(), None);
    host.transfer(Home).await;
    assert_eq!(host.read().await.unwrap(), Some(updated));
}

#[tokio::test]
async fn older_store_refused_for_empty_observations_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    for (table, _) in Observations::MAIN {
        host.db
            .execute(&format!("DELETE FROM {table} WHERE session_id='a'"), [])
            .unwrap();
    }
    for to in [Home, Main] {
        let file = dir.path().join(if to == Home {
            "before.sqlite"
        } else {
            "moved.sqlite"
        });
        host.db
            .execute("VACUUM INTO ?", [file.to_str().unwrap()])
            .unwrap();
        host.transfer(to).await;
        let old = open_store(&file).await;
        let doubts = old
            .recover_observations(&host.ledger, &dir.path().join("home"))
            .await
            .unwrap();
        assert_eq!(doubts.len(), 1);
        assert!(old.observation_snapshot("a").await.is_err());
        assert_eq!(old.observation_snapshot("b").await.unwrap(), None);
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

fn observation_crash_points(back: bool) -> &'static [&'static str] {
    if back {
        &[
            "before the main commit",
            "after the mark",
            "after the ledger commit",
            "before the ledger forgets",
        ]
    } else {
        &[
            "after the move is prepared",
            "after the mark",
            "before the ledger commit",
            "after the ledger commit",
            "after the end is noted",
        ]
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_at_each_observation_commit_boundary() {
    for back in [false, true] {
        for &point in observation_crash_points(back) {
            let dir = tempfile::tempdir().unwrap();
            let host = Host::new(dir.path()).await;
            let original = host.main().await;
            if back {
                host.transfer(Home).await;
                host.store
                    .sessions_stay()
                    .await
                    .side_of::<Observations>("a")
                    .await
                    .unwrap()
                    .unwrap()
                    .change(|tx, id| {
                        tx.execute(
                            "UPDATE core_observations_tasks SET source_rev=77 WHERE session_id=?",
                            [id],
                        )?;
                        tx.execute(
                            "UPDATE core_observations_events SET ts_ms=91 WHERE session_id=?",
                            [id],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();
                std::fs::write(dir.path().join("back"), "").unwrap();
            }
            if back && point == "after the mark" {
                for (table, _) in Observations::MAIN {
                    for change in ["insert", "update", "delete"] {
                        host.db
                            .execute(
                                &format!("DROP TRIGGER {table}_observations_by_session_{change}"),
                                [],
                            )
                            .unwrap();
                    }
                }
            }
            let rows = host.read().await.unwrap().unwrap_or(original);
            drop(host);
            kill_child(dir.path(), point);
            let host = Host::open(dir.path()).await;
            if matches!(
                point,
                "after the mark" | "before the ledger commit" | "after the ledger commit"
            ) {
                host.fenced(true);
                assert!(
                    host.db
                        .execute("DELETE FROM sessions WHERE id='a'", [])
                        .is_err()
                );
            }
            let committed = matches!(
                point,
                "after the ledger commit" | "after the end is noted" | "before the ledger forgets"
            );
            let home = committed != back;
            let doubts = host
                .store
                .recover_observations(&host.ledger, &dir.path().join("home"))
                .await
                .unwrap();
            assert!(doubts.is_empty(), "{point}: {doubts:?}");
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
                host.assert_removed();
            }
        }
    }
}

#[tokio::test]
async fn purge_requires_a_receipt_and_clears_rows_and_marks() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    let original = host.main().await;
    host.transfer(Home).await;
    host.ledger.install_core::<SessionTables>().unwrap();
    host.db
        .execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a'")
        .unwrap();
    assert_eq!(host.main().await, Rows::default());
    let at: i64 = host
        .db
        .query_row(
            "DELETE FROM session_purges WHERE session_id='a' RETURNING purged_at_ms",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(host.store.forget_purged_session_rows().await.unwrap(), 0);
    {
        let stay = host.store.sessions_stay().await;
        let here = stay.side_of::<Observations>("a").await.unwrap().unwrap();
        assert_eq!(here.rows(Observations::read).await.unwrap(), original);
    }
    host.db
        .execute("INSERT INTO session_purges VALUES('a',?)", [at])
        .unwrap();
    assert_eq!(host.store.forget_purged_session_rows().await.unwrap(), 1);
    assert_eq!(host.store.forget_purged_session_rows().await.unwrap(), 0);
    host.assert_removed();
    assert!(
        host.store
            .marked_sessions(Observations::NAME)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        host.ledger
            .read(|db| by_session::sessions(db, Observations::NAME))
            .unwrap()
            .is_empty()
    );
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
    async fn restored_ledger(dir: &Path, moved: bool) -> Self {
        let host = Self::new(dir).await;
        if moved {
            host.transfer(Home).await;
        }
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
        Self::start(dir, Startup::Restore { epoch_floor: 10 }).await
    }
}

#[tokio::test]
async fn restored_ledger_uses_shared_choice_or_confirmed_purge() {
    for moved in [false, true] {
        for purge in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let host = Host::restored_ledger(dir.path(), moved).await;
            let rows = host.main().await;
            let doubts = host
                .store
                .recover_observations(&host.ledger, &dir.path().join("home"))
                .await
                .unwrap();
            assert_eq!(doubts.len(), 1);
            assert!(host.read().await.is_err());
            host.fenced(true);
            let shown = host
                .store
                .observation_difference("a")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(shown["home"].is_object(), moved);
            if purge {
                host.ledger.install_core::<SessionTables>().unwrap();
                host.db
                    .execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions WHERE id='a'")
                    .unwrap();
                host.store.forget_purged_session_rows().await.unwrap();
                assert!(
                    host.store
                        .marked_sessions(Observations::NAME)
                        .await
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    host.ledger
                        .read(|db| by_session::sessions(db, Observations::NAME))
                        .unwrap()
                        .is_empty()
                );
                if moved {
                    host.assert_removed();
                }
            } else {
                host.store
                    .settle_observations("a", Keep::Main, shown["accept"].as_str().unwrap())
                    .await
                    .unwrap();
                assert_eq!(host.read().await.unwrap(), None);
                assert_eq!(host.main().await, rows);
                host.transfer(Home).await;
                assert_eq!(host.read().await.unwrap(), Some(rows));
            }
        }
    }
}

#[tokio::test]
async fn observation_tables_and_choices_follow_the_shared_contract() {
    let case = Case::<Observations> {
        main: |store, id| {
            Box::pin(async move {
                let pool = &store.sqlite().pool;
                sql::query("INSERT INTO subagent_events VALUES($1,'child',1,20,'epoch',42,'{}',1)")
                    .bind(id)
                    .execute(pool)
                    .await?;
                sql::query("INSERT INTO session_worker_task_observations VALUES($1,'worker','kind','owner',11,4,'[]',0)")
                .bind(id).execute(pool).await?;
                Ok(())
            })
        },
        ends: |_, _| Box::pin(async { Ok(()) }),
        later: |tx, id| {
            tx.execute(
                "UPDATE core_observations_tasks SET worker_exited=1 WHERE session_id=?",
                [id],
            )?;
            tx.execute(
                "UPDATE core_observations_events SET ts_ms=99 WHERE session_id=?",
                [id],
            )?;
            Ok(())
        },
        also_reads: &[],
        with: || (),
    };
    a_session_can_always_be_chosen(&case).await;
}

#[test]
fn a_choice_never_reopens_a_retired_report() {
    let mut current = Rows::default();
    current.tasks.push((
        "worker".into(),
        "kind".into(),
        "owner".into(),
        11,
        4,
        "[]".into(),
        0,
    ));
    let mut exited = current.clone();
    exited.tasks[0].6 = 1;
    assert_eq!(
        Observations::join(current, Some(&exited), &()).unwrap(),
        exited
    );
}

#[tokio::test]
async fn observation_reader_refuses_a_snapshot_of_the_same_move() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    host.transfer(Home).await;
    let rows = host.read().await.unwrap().unwrap();
    // Before startup records a restore, only the file itself says it is a copy.
    let db = Connection::open(dir.path().join("home/home.sqlite3")).unwrap();
    let live: i64 = db
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    db.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)
        .unwrap();
    let refused = host.read().await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains(crate::store::ledger_place::OLDER_COPY),
        "{refused}"
    );
    db.pragma_update(None, "application_id", live).unwrap();
    assert_eq!(host.read().await.unwrap(), Some(rows));
}

#[tokio::test]
async fn observation_change_within_another_commit_rolls_back_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    host.transfer(Home).await;
    host.ledger.install_core::<SessionTables>().unwrap();
    let stay = host.store.sessions_stay().await;
    let here = stay.side_of::<Observations>("a").await.unwrap().unwrap();
    let before = here.rows(Observations::read).await.unwrap();
    let error = host
        .ledger
        .core::<SessionTables, ()>(WriteClass::Control, move |tx| {
            let part = here.within(tx)?;
            Observations::clear(&part, "a")?;
            assert_eq!(Observations::read(&part, "a")?, Rows::default());
            anyhow::bail!("rollback outer commit")
        })
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("rollback outer commit"),
        "{error}"
    );
    drop(stay);
    assert_eq!(host.read().await.unwrap(), Some(before));
}

#[test]
fn a_choice_keeps_retired_reports_found_only_on_the_other_side() {
    let report = |owner: &str, exited| -> Task {
        (
            "worker".into(),
            "kind".into(),
            owner.into(),
            17,
            5,
            "[1]".into(),
            exited,
        )
    };
    let mut kept = Rows::default();
    kept.tasks.push(report("b", 0));
    let mut other = Rows::default();
    other
        .tasks
        .extend([report("a", 1), report("c", 0), report("d", 1)]);

    let joined = Observations::join(kept, Some(&other), &()).unwrap();
    assert_eq!(
        joined.tasks,
        [report("a", 1), report("b", 0), report("d", 1)]
    );
    assert_eq!(
        Observations::join(joined.clone(), Some(&other), &()).unwrap(),
        joined
    );
}
