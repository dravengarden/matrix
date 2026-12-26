use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::{fixtures::session, preferences::faults::KILL_AT},
};
use std::{os::unix::process::ExitStatusExt as _, path::PathBuf, process::Command};

const BOTH: [Collection; 2] = [Collection::Supply, Collection::Portolan];
const WRITES: &[u32] = &[ledger_format::SUPPLY_PORTOLAN];
const DIR: &str = "MATRIX_TEST_SUPPLY_PORTOLAN_DIR";
const DATA: &str = "
    INSERT INTO agents(owner_user_id,id,name,archived,current_revision) VALUES('u','a','name',0,1);
    INSERT INTO agent_revisions VALUES('u','a',1,1,'{}');
    INSERT INTO providers VALUES('u','p',1,'key',hex(zeroblob(32)),'{  }');
    INSERT INTO models VALUES('u','m',1,'payload');
    INSERT INTO offerings VALUES('u','o',1,'p',1,'m',1,'{}');
    INSERT INTO agent_offering_shortlists VALUES('u','a',1,'o',1,1);
    INSERT INTO custom_endpoints VALUES('u','key',1,'label','url','origin','path',
        'openai_chat',1,'[]',hex(zeroblob(32)),1);
    INSERT INTO portolan_audit VALUES(1,'u','op','digest','actor',1,123,'projection',NULL);
    INSERT INTO portolan_outbox VALUES(1,NULL,0);
    INSERT INTO portolan_watermark VALUES(1,1,0,0,1);
    INSERT INTO portolan_approvals VALUES('proof','u','op','digest');";

// The registry is a separate migration. Supply needs its two witnesses, not
// a test copy of any account or of that migration's writers.
struct Registry;

impl CoreTables for Registry {
    const NAME: &'static str = Supply::AFTER;
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_account_registry_moved(singleton INTEGER PRIMARY KEY, generation TEXT NOT NULL) STRICT;",
    ];
}

struct Host {
    root: PathBuf,
    home: PathBuf,
    floor: PathBuf,
    store: Store,
    ledger: Ledger,
}

impl Host {
    async fn open(root: &Path) -> Self {
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let floor = root.join("floor");
        let text = format!(
            r#"{{"schema":1,"readerSchema":{}}}"#,
            ledger_format::SUPPLY_PORTOLAN
        );
        std::fs::write(&floor, text).unwrap();
        let url = format!("sqlite://{}/main.sqlite?mode=rwc", root.display());
        let store = Store::connect(&url, root.join("artifacts")).await.unwrap();
        Box::pin(store.migrate()).await.unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let ledger =
            Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap());
        Self {
            root: root.to_owned(),
            home,
            floor,
            store,
            ledger,
        }
    }

    fn db(&self) -> Connection {
        Connection::open(self.root.join("main.sqlite")).unwrap()
    }

    async fn prepare(&self, part: Collection) {
        match part {
            Collection::Supply => {
                self.ledger.install_core::<Registry>().unwrap();
                self.ledger
                    .core::<Registry, _>(WriteClass::Control, |tx| {
                        tx.execute(
                            "INSERT INTO core_account_registry_moved VALUES(1,'reg')",
                            [],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();
                self.store
                    .set_mark(Supply::AFTER, Some("moved:reg"))
                    .await
                    .unwrap();
            }
            Collection::Portolan => {
                Box::pin(
                    self.store
                        .move_catalog_for_test(&self.home, &self.ledger, &self.floor),
                )
                .await
                .unwrap();
            }
        }
    }

    async fn send(&self, part: Collection) -> Result<()> {
        run!(
            part,
            send,
            &self.store,
            &self.home,
            &self.ledger,
            &self.floor,
            WRITES
        )
    }

    async fn locate(&self, part: Collection) -> Result<DomainPlace> {
        part.locate(&self.store, &self.home).await
    }

    async fn read(&self, part: Collection) -> Rows {
        part.read(&self.store).await.unwrap()
    }

    async fn back(&self, part: Collection) {
        part.return_to_main(&self.store, &self.ledger)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn both_moves_are_dark_and_require_their_own_predecessor_in_both_stores() {
    for part in BOTH {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::open(dir.path()).await;
        assert!(
            part.move_to_home(&host.store, &host.home, &host.ledger, &host.floor)
                .await
                .is_err()
        );
        assert!(host.send(part).await.is_err());
        let name = match part {
            Collection::Supply => Supply::AFTER,
            Collection::Portolan => Portolan::AFTER,
        };
        host.prepare(part).await;
        let mark = host.store.mark(name).await.unwrap().unwrap();
        host.store
            .set_mark(name, Some("moved:another"))
            .await
            .unwrap();
        assert!(host.send(part).await.is_err());
        assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Main);
        host.store.set_mark(name, Some(&mark)).await.unwrap();
        host.send(part).await.unwrap();
        assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Home);
        assert!(host.read(part).await.values().all(Vec::is_empty));
        host.back(part).await;
    }
}

#[tokio::test]
async fn catalog_must_settle_its_debt_first() {
    use crate::store::agents::home::rows::CatalogTables;
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    host.prepare(Collection::Portolan).await;
    host.ledger
        .core::<CatalogTables, _>(WriteClass::Control, |tx| {
            tx.execute("INSERT INTO core_catalog_owed VALUES('u','w','[]')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let error = host.send(Collection::Portolan).await.unwrap_err();
    assert!(format!("{error:#}").contains("finish the catalog"));
}

#[tokio::test]
async fn all_nine_tables_are_fenced_and_a_session_still_purges() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    Box::pin(host.store.insert_session(&session("trash")))
        .await
        .unwrap();
    host.db().execute_batch(DATA).unwrap();
    let mut before = Vec::new();
    for part in BOTH {
        host.prepare(part).await;
        host.locate(part).await.unwrap();
        let rows = host.read(part).await;
        assert!(rows.values().all(|r| r.len() == 1));
        host.send(part).await.unwrap();
        assert_eq!(host.read(part).await, rows);
        for name in rows.keys() {
            for query in [
                format!("INSERT INTO {name} SELECT * FROM {name}"),
                format!("UPDATE {name} SET rowid=rowid"),
                format!("DELETE FROM {name}"),
            ] {
                let error = host.db().execute(&query, []).unwrap_err();
                assert!(error.to_string().contains("have moved"), "{query}: {error}");
            }
        }
        before.push((part, rows));
    }
    host.store.delete_session("trash").await.unwrap();
    assert_eq!(Box::pin(host.store.purge_deleted(-1)).await.unwrap(), 1);
    for (part, rows) in before {
        assert_eq!(host.read(part).await, rows);
        host.back(part).await;
        assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Main);
        assert_eq!(host.read(part).await, rows);
        host.send(part).await.unwrap();
        host.back(part).await;
    }
    host.db()
        .execute_batch("DELETE FROM portolan_outbox; DELETE FROM agent_offering_shortlists;")
        .unwrap();
}

#[tokio::test]
async fn an_older_main_copy_requires_a_fresh_explicit_choice() {
    for part in BOTH {
        for keep in [DomainPlace::Home, DomainPlace::Main] {
            let dir = tempfile::tempdir().unwrap();
            let host = Host::open(dir.path()).await;
            host.db().execute_batch(DATA).unwrap();
            host.prepare(part).await;
            host.locate(part).await.unwrap();
            let old = host.read(part).await;
            let backup = dir.path().join("older.sqlite");
            host.db()
                .execute("VACUUM INTO ?", [backup.to_str().unwrap()])
                .unwrap();
            host.db()
                .execute_batch(
                    "UPDATE models SET payload='new'; UPDATE portolan_outbox SET commit_oid='new'",
                )
                .unwrap();
            host.send(part).await.unwrap();
            let new = host.read(part).await;
            assert_ne!(old, new);
            drop(host);
            // Open the actual earlier backup with the ledger that has the move.
            let restored = dir.path().join("restored");
            std::fs::create_dir(&restored).unwrap();
            std::fs::rename(backup, restored.join("main.sqlite")).unwrap();
            std::fs::rename(dir.path().join("home"), restored.join("home")).unwrap();
            let host = Host::open(&restored).await;
            assert!(host.locate(part).await.is_err());
            assert!(part.read(&host.store).await.is_err());
            assert!(
                part.return_to_main(&host.store, &host.ledger)
                    .await
                    .is_err()
            );
            assert!(
                part.settle(&host.store, &host.ledger, keep, "stale")
                    .await
                    .is_err()
            );
            let token = part.difference(&host.store).await.unwrap();
            part.settle(&host.store, &host.ledger, keep, &token)
                .await
                .unwrap();
            assert_eq!(host.locate(part).await.unwrap(), keep);
            assert_eq!(
                host.read(part).await,
                if keep == DomainPlace::Main { old } else { new }
            );
        }
    }
}

#[tokio::test]
async fn empty_ledger_without_this_generation_is_not_a_completed_return() {
    for part in BOTH {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::open(dir.path()).await;
        host.prepare(part).await;
        host.send(part).await.unwrap();
        host.back(part).await;
        let name = match part {
            Collection::Supply => Supply::NAME,
            Collection::Portolan => Portolan::NAME,
        };
        host.store
            .set_mark(name, Some("moving:other"))
            .await
            .unwrap();
        assert!(host.locate(part).await.is_err());
        let token = part.difference(&host.store).await.unwrap();
        part.settle(&host.store, &host.ledger, DomainPlace::Main, &token)
            .await
            .unwrap();
        assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Main);
    }
}

#[tokio::test]
#[ignore = "invoked at each durable boundary by killed_moves_resume"]
async fn child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let root = Path::new(&dir);
    let part = if root.join("supply").exists() {
        Collection::Supply
    } else {
        Collection::Portolan
    };
    let host = Host::open(root).await;
    match host.locate(part).await.unwrap() {
        DomainPlace::Main => host.send(part).await.unwrap(),
        DomainPlace::Home => host.back(part).await,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_moves_resume() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for part in BOTH {
        for back in [false, true] {
            let mut points = vec![
                ("between the first marks", false),
                ("before the ledger commit", false),
                ("after the ledger commit", true),
                ("before the end is noted", true),
                ("between the last marks", true),
                ("after the end is noted", true),
            ];
            if back {
                points.extend([
                    ("after the main commit", false),
                    ("inside the collection return", false),
                ]);
            } else {
                points.extend([
                    ("before the mark", false),
                    ("after the mark", false),
                    ("inside the collection import", false),
                ]);
            }
            for (point, committed) in points {
                let dir = tempfile::tempdir().unwrap();
                if part == Collection::Supply {
                    std::fs::write(dir.path().join("supply"), []).unwrap();
                }
                let host = Host::open(dir.path()).await;
                host.db().execute_batch(DATA).unwrap();
                host.prepare(part).await;
                host.locate(part).await.unwrap();
                let expected = host.read(part).await;
                if back {
                    host.send(part).await.unwrap();
                }
                drop(host);
                let status = Command::new(std::env::current_exe().unwrap())
                    .args([
                        &format!("{module}::child"),
                        "--exact",
                        "--ignored",
                        "--nocapture",
                    ])
                    .env(DIR, dir.path())
                    .env(KILL_AT, point)
                    .status()
                    .unwrap();
                assert_eq!(
                    status.signal(),
                    Some(9),
                    "{part:?} {back} {point}: {status}"
                );
                let host = Host::open(dir.path()).await;
                let place = host.locate(part).await.unwrap();
                assert_eq!(
                    place == DomainPlace::Home,
                    committed != back,
                    "{part:?} {back} {point}"
                );
                assert_eq!(host.read(part).await, expected);
                if place == DomainPlace::Main {
                    host.send(part).await.unwrap();
                }
                host.back(part).await;
                assert_eq!(host.read(part).await, expected);
            }
        }
    }
}
