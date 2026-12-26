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

async fn registry(store: &Store, ledger: &Ledger, home: &Path) -> Result<()> {
    use crate::store::{ledger_place::choice_tests::move_out, provider_accounts::home::Tables};
    store.locate_domain::<Tables>(Some(home.to_owned())).await?;
    store.connect_domain::<Tables>(ledger).await?;
    Box::pin(move_out::<Tables>(
        home.parent().context("test root")?,
        store,
        ledger,
    ))
    .await;
    Ok(())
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
            Collection::Supply => registry(&self.store, &self.ledger, &self.home)
                .await
                .unwrap(),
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
        part.connect(&self.store, &self.ledger).await.unwrap();
        part.return_to_main(&self.store).await.unwrap();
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
            Collection::Supply => Supply::PREDECESSOR,
            Collection::Portolan => Portolan::PREDECESSOR,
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
async fn portolan_returns_after_catalog_has_already_returned() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    let part = Collection::Portolan;
    host.db().execute_batch(DATA).unwrap();
    host.prepare(part).await;
    host.send(part).await.unwrap();
    let expected = host.read(part).await;
    Box::pin(host.store.return_catalog(&host.ledger))
        .await
        .unwrap();
    assert_eq!(host.store.catalog_domain_place().await, DomainPlace::Main);
    assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Home);
    assert_eq!(host.read(part).await, expected);
    host.back(part).await;
    assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Main);
    assert_eq!(host.read(part).await, expected);
    assert!(host.send(part).await.is_err());
}

fn assert_guarded(db: &Connection, rows: &Rows) {
    for name in rows.keys() {
        for query in [
            format!("INSERT INTO {name} SELECT * FROM {name}"),
            format!("UPDATE {name} SET rowid=rowid"),
            format!("DELETE FROM {name}"),
        ] {
            let error = db.execute(&query, []).unwrap_err();
            assert!(error.to_string().contains("have moved"), "{query}: {error}");
        }
    }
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
        assert_guarded(&host.db(), &rows);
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

async fn older_main(root: &Path, part: Collection) -> (PathBuf, Rows, Rows) {
    let host = Host::open(root).await;
    host.db().execute_batch(DATA).unwrap();
    host.prepare(part).await;
    host.locate(part).await.unwrap();
    let old = host.read(part).await;
    let backup = root.join("older.sqlite");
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
    let restored = root.join("restored");
    std::fs::create_dir(&restored).unwrap();
    std::fs::rename(backup, restored.join("main.sqlite")).unwrap();
    std::fs::rename(root.join("home"), restored.join("home")).unwrap();
    (restored, old, new)
}

async fn incompatible_main(setup: &str, reason: &str) {
    let part = Collection::Supply;
    let dir = tempfile::tempdir().unwrap();
    let (restored, _, _) = older_main(dir.path(), part).await;
    let host = Host::open(&restored).await;
    host.db().execute_batch(setup).unwrap();
    let main = rows::main::<Supply>(&host.store).await.unwrap();
    assert!(host.locate(part).await.is_err());
    assert!(part.connect(&host.store, &host.ledger).await.is_err());
    let shown = part.doubt(&host.store).await.unwrap().unwrap();
    assert!(shown["home"]["refused"].as_str().unwrap().contains(reason));
    assert!(shown["main"]["refused"].is_null());
    let token = shown["accept"].as_str().unwrap();
    let error = part
        .settle(&host.store, Keep::Home, token)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains(reason));
    assert!(host.store.last_choice::<Supply>().await.unwrap().is_none());
    assert!(part.read(&host.store).await.is_err());
    part.settle(&host.store, Keep::Main, token).await.unwrap();
    assert_eq!(host.read(part).await, main);
}

#[tokio::test]
async fn supply_refuses_a_shortlist_without_its_agent_revision_before_choice() {
    incompatible_main(
        "INSERT INTO agent_revisions VALUES('u','a',2,1,'{}');
         UPDATE agents SET current_revision=2;
         UPDATE agent_offering_shortlists SET agent_revision=2;
         DELETE FROM agent_revisions WHERE revision=1;",
        "agent revision",
    )
    .await;
}

#[tokio::test]
async fn supply_refuses_to_orphan_a_tool_grant_before_choice() {
    incompatible_main(
        "INSERT INTO offerings VALUES('u','o',2,'p',1,'m',1,'{}');
         INSERT INTO specialized_tool_grants VALUES(
           'u','grant','a',1,'tool',1,'apply','o',2,'account',1,'entitlement',10,1,0,0,0,1,NULL);",
        "tool grant",
    )
    .await;
}

#[tokio::test]
async fn supply_preserves_the_exact_pair_on_choice_and_return() {
    use std::os::unix::fs::PermissionsExt as _;
    let part = Collection::Supply;
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let (root, old, new) = older_main(dir.path(), part).await;
        let host = Host::open(&root).await;
        assert!(host.locate(part).await.is_err());
        assert!(part.connect(&host.store, &host.ledger).await.is_err());
        let shown = part.doubt(&host.store).await.unwrap().unwrap();
        part.settle(&host.store, keep, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        let choice = host.store.last_choice::<Supply>().await.unwrap().unwrap();
        let path = Path::new(choice["both_sides"].as_str().unwrap());
        let check = |file: &Path| {
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            assert_eq!(saved["main"], serde_json::json!(old));
            assert_eq!(saved["home"], serde_json::json!(new));
            assert_eq!(saved["until_ms"], i64::MAX);
        };
        check(path);
        if keep == Keep::Home {
            std::fs::remove_file(path).unwrap();
            drop(host);
            let host = Host::open(&root).await;
            host.locate(part).await.unwrap();
            host.back(part).await;
            let files: Vec<_> = std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            assert_eq!(files.len(), 1);
            check(&files[0]);
            assert_eq!(host.read(part).await, new);
        }
    }
}

#[tokio::test]
async fn an_older_main_copy_requires_a_fresh_explicit_choice() {
    for part in BOTH {
        for keep in [Keep::Home, Keep::Main] {
            let dir = tempfile::tempdir().unwrap();
            let (restored, old, new) = older_main(dir.path(), part).await;
            let host = Host::open(&restored).await;
            assert!(host.locate(part).await.is_err());
            assert!(part.read(&host.store).await.is_err());
            assert!(part.return_to_main(&host.store).await.is_err());
            assert_guarded(&host.db(), &old);
            assert!(part.connect(&host.store, &host.ledger).await.is_err());
            let shown = part.doubt(&host.store).await.unwrap().unwrap();
            let token = shown["accept"].as_str().unwrap();
            let table = if part == Collection::Supply {
                "models"
            } else {
                "portolan_outbox"
            };
            let ids = if part == Collection::Supply {
                serde_json::json!([["u", "m", 1]])
            } else {
                serde_json::json!([[1]])
            };
            assert_eq!(shown["main"]["loses"][table], ids);
            assert_eq!(shown["home"]["loses"][table], ids);
            assert!(!shown.to_string().contains("\"proof\""));
            assert!(part.settle(&host.store, keep, "stale").await.is_err());
            part.settle(&host.store, keep, token).await.unwrap();
            assert!(part.doubt(&host.store).await.unwrap().is_none());
            let expected = if keep == Keep::Main { old } else { new };
            drop(host);
            let host = Host::open(&restored).await;
            let place = host.locate(part).await.unwrap();
            assert_eq!(host.read(part).await, expected);
            if keep == Keep::Home {
                assert_eq!(place, DomainPlace::Home);
                assert_guarded(&host.db(), &expected);
                // Location alone permits reads, but cannot authorize a return.
                assert!(part.return_to_main(&host.store).await.is_err());
                assert_eq!(host.read(part).await, expected);
                host.back(part).await;
                assert_eq!(host.read(part).await, expected);
            } else {
                assert_eq!(place, DomainPlace::Main);
            }
        }
    }
}

#[tokio::test]
async fn an_older_ledger_of_the_same_supply_or_portolan_move_requires_another_choice() {
    use crate::file_origin::{Origins, SNAPSHOT_ID};
    for part in BOTH {
        let dir = tempfile::tempdir().unwrap();
        let (root, _, _) = older_main(dir.path(), part).await;
        let host = Host::open(&root).await;
        let file = host.home.join("home.sqlite3");
        let old = root.join("before-choice.sqlite3");
        Connection::open(&file)
            .unwrap()
            .execute("VACUUM INTO ?", [old.to_str().unwrap()])
            .unwrap();
        Connection::open(&old)
            .unwrap()
            .pragma_update(None, "application_id", SNAPSHOT_ID)
            .unwrap();
        if part == Collection::Portolan {
            host.db()
                .execute_batch(
                    "INSERT INTO portolan_approvals VALUES('spent','u','later','digest')",
                )
                .unwrap();
        }
        assert!(host.locate(part).await.is_err());
        assert!(part.connect(&host.store, &host.ledger).await.is_err());
        let shown = part.doubt(&host.store).await.unwrap().unwrap();
        part.settle(&host.store, Keep::Home, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        let chosen = host.read(part).await;
        if part == Collection::Portolan {
            assert_eq!(chosen["portolan_approvals"].len(), 2);
        }
        drop(host);

        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", file.display()));
        }
        std::fs::rename(old, &file).unwrap();
        let home = root.join("home");
        let origins = Origins::default();
        origins.locate(home.clone());
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let restored = HomeWriter::open_observed(
            &home,
            10,
            1024,
            Startup::Restore { epoch_floor: 1 },
            evidence,
            Some(&origins),
        )
        .unwrap();
        drop(restored);
        let host = Host::open(&root).await;
        assert!(host.locate(part).await.is_err());
        assert!(part.connect(&host.store, &host.ledger).await.is_err());
        assert!(part.read(&host.store).await.is_err());
        let shown = part.doubt(&host.store).await.unwrap().unwrap();
        part.settle(&host.store, Keep::Home, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(host.read(part).await, chosen);
        drop(host);
        let host = Host::open(&root).await;
        assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Home);
        assert_eq!(host.read(part).await, chosen);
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
        let shown = part.doubt(&host.store).await.unwrap().unwrap();
        assert!(shown["home"].is_null());
        let token = shown["accept"].as_str().unwrap();
        part.settle(&host.store, Keep::Main, token).await.unwrap();
        assert_eq!(host.locate(part).await.unwrap(), DomainPlace::Main);
    }
}

fn kill(root: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::child"),
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(DIR, root)
        .env(KILL_AT, point)
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_choices_leave_the_tables_guarded_until_resolved() {
    for part in BOTH {
        for (keep, point) in [
            (Keep::Main, "after the choice is noted"),
            (Keep::Main, "before the settled rows"),
            (Keep::Main, "after the settled rows"),
            (Keep::Main, "after the ledger commit"),
            (Keep::Home, "after the choice is noted"),
            (Keep::Home, "after the ledger commit"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (root, old, new) = older_main(dir.path(), part).await;
            if part == Collection::Supply {
                std::fs::write(root.join("supply"), []).unwrap();
            }
            std::fs::write(root.join("choice"), serde_json::to_vec(&keep).unwrap()).unwrap();
            kill(&root, point);
            let host = Host::open(&root).await;
            assert!(host.locate(part).await.is_err());
            assert_guarded(&host.db(), &old);
            assert!(part.connect(&host.store, &host.ledger).await.is_err());
            let shown = part.doubt(&host.store).await.unwrap().unwrap();
            assert_eq!(shown["last_choice"]["keep"], serde_json::json!(keep));
            let token = shown["accept"].as_str().unwrap();
            part.settle(&host.store, keep, token).await.unwrap();
            assert_eq!(
                host.read(part).await,
                if keep == Keep::Main { old } else { new }
            );
        }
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
    if let Ok(choice) = std::fs::read(root.join("choice")) {
        let keep = if choice == br#""main""# {
            Keep::Main
        } else {
            Keep::Home
        };
        assert!(host.locate(part).await.is_err());
        assert!(part.connect(&host.store, &host.ledger).await.is_err());
        let shown = part.doubt(&host.store).await.unwrap().unwrap();
        part.settle(&host.store, keep, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        return;
    }
    match host.locate(part).await.unwrap() {
        DomainPlace::Main => host.send(part).await.unwrap(),
        DomainPlace::Home => host.back(part).await,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_moves_resume() {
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
                kill(dir.path(), point);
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

// Use the shared harness with the actual prerequisite check still in the move.
// The host has opened our ledger before it asks for the fixture's main rows.
async fn seed<D: Set + Domain>(store: &Store) -> Result<()> {
    use crate::store::agents::home::rows::CatalogTables;
    let ledger = D::place(store).opened().context("test Home is not open")?;
    if D::PREDECESSOR == "catalog" {
        ledger.install_core::<CatalogTables>()?;
        ledger.core::<CatalogTables, _>(WriteClass::Control, |tx| {
            tx.execute("INSERT INTO core_catalog_moved(singleton,rows,digest,at_ms,generation) VALUES(1,0,'',1,'cat')",[])?;
            Ok(())
        }).await?;
        store.set_mark(D::PREDECESSOR, Some("moved:cat")).await?;
    } else {
        let home = D::place(store).looked().context("missing test Home")?;
        registry(store, &ledger, &home).await?;
    }
    for statement in DATA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        store.execute_for_test(statement).await?;
    }
    Ok(())
}

// A later revision of a model payload or a delivery receipt under the same key.
// Update the integrity digest in the same transaction as the row.
fn later<D: Set + Domain<Rows = Rows>>(tx: &CoreTx<'_, D>, table: &str, cells: &str) -> Result<()> {
    let mut rows = D::read(tx)?;
    let name = D::NAME;
    rows.get_mut(table).context("missing test table")?[0] = cells.to_owned();
    let update = format!("UPDATE core_{name}_rows SET cells=? WHERE source=? AND position=0");
    ensure!(
        tx.execute(&update, [cells, table])? == 1,
        "missing test row"
    );
    let digest = hex_sha256(&serde_json::to_vec(&rows)?);
    tx.execute(&format!("UPDATE core_{name}_moved SET digest=?"), [digest])?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn both_collections_pass_the_shared_choice_suite() {
    use crate::store::ledger_place::choice_tests::{Restored, a_choice_always_works};
    Box::pin(a_choice_always_works(&Restored::<Supply> {
        main: |store| Box::pin(seed::<Supply>(store)),
        later: |tx| later(tx, "models", r#"["u","m",1,"later"]"#),
        also_reads: &[],
        with: || {
            let mut refs = rows::References::default();
            refs.agents.insert(("u".into(), "a".into(), 1));
            refs
        },
    }))
    .await;
    Box::pin(a_choice_always_works(&Restored::<Portolan> {
        main: |store| Box::pin(seed::<Portolan>(store)),
        later: |tx| later(tx, "portolan_outbox", r#"[1,"commit",1]"#),
        also_reads: &[],
        with: rows::References::default,
    }))
    .await;
}

#[test]
fn choice_keeps_spent_proofs_and_blocks_automatic_repush() {
    let rows = Rows::from([
        (
            "portolan_approvals".into(),
            vec![r#"["proof-one","u","op1","digest"]"#.into()],
        ),
        ("portolan_outbox".into(), vec![r#"[1,"commit",0]"#.into()]),
        ("portolan_watermark".into(), vec!["[1,1,1,0,0]".into()]),
    ]);
    let mut other = rows.clone();
    other.insert(
        "portolan_approvals".into(),
        vec![r#"["proof-two","u","op2","digest"]"#.into()],
    );
    let refs = rows::References::default();
    let joined = Portolan::join(rows.clone(), Some(&other), &refs).unwrap();
    assert_eq!(joined["portolan_approvals"].len(), 2);
    assert_eq!(joined["portolan_outbox"], rows["portolan_outbox"]);
    assert_eq!(joined["portolan_watermark"], ["[1,1,1,0,1]"]);
    assert_eq!(
        Portolan::join(joined.clone(), Some(&other), &refs).unwrap(),
        joined
    );
    let copy = Portolan::copy(&joined).unwrap();
    assert_eq!(
        copy["portolan_approvals"],
        serde_json::json!([["u", "op1"], ["u", "op2"]])
    );
    assert!(!copy.to_string().contains("proof"));
    assert!(!copy.to_string().contains("digest"));
}

#[test]
fn portolan_preserves_both_histories_without_exposing_approvals() -> Result<()> {
    let history = |projection: &str, gap: i64| {
        Rows::from([
            (
                "portolan_audit".into(),
                vec![
                    serde_json::json!([
                        1, "u", "op", "digest", "actor", 1, 123, projection, "proof"
                    ])
                    .to_string(),
                ],
            ),
            (
                "portolan_approvals".into(),
                vec![r#"["proof","u","op","digest"]"#.into()],
            ),
            (
                "portolan_watermark".into(),
                vec![format!("[1,1,1,1,{gap}]")],
            ),
            ("portolan_outbox".into(), vec![r#"[1,"oid",1]"#.into()]),
        ])
    };
    let text = r#"{ "future": "keep this text" }"#;
    let a = history(text, 1);
    let b = history("earlier", 0);
    let refs = rows::References::default();
    for (own, other, expected) in [(&a, &b, text), (&b, &a, "earlier")] {
        let copy = Portolan::copy(own)?;
        assert_eq!(copy["portolan_audit"][0][7], expected);
        assert_eq!(
            copy["portolan_outbox"],
            serde_json::json!(own["portolan_outbox"])
        );
        assert_eq!(
            copy["portolan_watermark"],
            serde_json::json!(own["portolan_watermark"])
        );
        assert!(!copy.to_string().contains("proof"));
        assert!(!copy.to_string().contains("digest"));
        assert!(!Portolan::facts(own).to_string().contains(expected));
        let joined = Portolan::join(own.clone(), Some(other), &refs)?;
        assert_eq!(joined["portolan_watermark"], ["[1,1,1,1,1]"]);
        assert_eq!(joined["portolan_approvals"], own["portolan_approvals"]);
    }
    let mut empty = b.clone();
    for rows in empty.values_mut() {
        rows.clear();
    }
    let mut pending = b.clone();
    pending.insert("portolan_outbox".into(), vec!["[1,null,0]".into()]);
    assert_eq!(
        Portolan::join(empty, Some(&pending), &refs)?["portolan_watermark"],
        ["[1,0,0,0,1]"]
    );
    for row in [
        r#"["different","u","op","digest"]"#,
        r#"["proof","u","other","digest"]"#,
    ] {
        let mut conflict = b.clone();
        conflict.insert("portolan_approvals".into(), vec![row.into()]);
        assert!(Portolan::join(a.clone(), Some(&conflict), &refs).is_err());
        assert!(Portolan::join(conflict, Some(&a), &refs).is_err());
    }
    Ok(())
}
