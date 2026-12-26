use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::preferences::faults::failing_at,
};

struct Start {
    dir: tempfile::TempDir,
    store: Store,
    db: Connection,
    ledger: Ledger,
}

const WRITES: &[u32] = &[QUOTA_ADMISSION];

impl Start {
    async fn open(dir: &Path, name: &str) -> Result<Store> {
        let url = format!("sqlite://{}?mode=rwc", dir.join(name).display());
        let store = Store::connect(&url, dir.join("artifacts")).await?;
        store.migrate().await?;
        for file in [DataFile::Main, DataFile::Ledger] {
            store.origins.suppose(file, None);
        }
        Ok(store)
    }

    async fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Self::open(dir.path(), "main").await?;
        let db = Connection::open(dir.path().join("main"))?;
        db.execute_batch("
            INSERT INTO provider_account_reset_schedules VALUES('owner','acct',123,456,2,'named','authority');
            INSERT INTO scheduled_provider_actions VALUES('example','rate_limit_reset',123,'lane',3,NULL);
            INSERT INTO provider_action_logs(provider,action,trigger,status,phase,message,created_at_ms)
                VALUES('other','rate_limit_reset','scheduled','unknown','timer','uncertain',100);
            INSERT INTO p10_management_profiles VALUES('owner','call_policy','profile',1,'{}','[]',hex(zeroblob(32)),0,'actor',1,'op');
            INSERT INTO p10_profile_bindings VALUES('owner','agent','agent',1,'call_policy','profile',1,hex(zeroblob(32)),1);
            INSERT INTO p10_account_grants VALUES('owner','grant','grantee','acct','key','entitlement','test',
                '[]','[]','[]','{}','{}',100,NULL,1,1,1);
            INSERT INTO p10_admission_records VALUES('owner','admit','session',0,'effect','operation',hex(zeroblob(32)),
                1,1,'[1]',hex(zeroblob(32)),'pre_p7',NULL,NULL,'{}','runtime','execution','supply',hex(zeroblob(32)),1,'admitted',NULL,1);
            INSERT INTO p10_reservation_ledger VALUES('owner','operation','effect','pool','window','tokens',hex(zeroblob(32)),
                1,1,1,999,42,NULL,'unknown',1,NULL,'admit','[1]',1,2);
            INSERT INTO passive_spend_ledger(owner_user_id,receipt_id,contribution_key,account_id,cost_provenance,billing_mode,charge_kind,recorded_at_ms)
                VALUES('owner','receipt','part','acct','unknown','subscription','turn',1);
            INSERT INTO agents(owner_user_id,id,name,archived,current_revision) VALUES('owner','agent','test',0,1);
            INSERT INTO agent_revisions VALUES('owner','agent',1,1,'{}');
            INSERT INTO providers VALUES('owner','provider',1,'test',hex(zeroblob(32)),'{}');
            INSERT INTO models VALUES('owner','model',1,'{}');
            INSERT INTO offerings VALUES('owner','offering',1,'provider',1,'model',1,'{}');
            INSERT INTO specialized_tool_grants VALUES('owner','grant','agent',1,'tool',1,'embed','offering',1,
                'acct',1,'entitlement',100,99,1,2,0,1,NULL);
            INSERT INTO specialized_tool_holds VALUES('owner','operation','grant','embed',2,NULL,'uncertain',NULL,1,2);
            INSERT INTO p10_admission_freezes(scope,capability,state,reason,freeze_epoch,frozen_at_ms,updated_at_ms)
                VALUES('scope','cap','frozen','hold',1,1,1);
        ")?;
        let home = dir.path().join("home");
        std::fs::create_dir(&home)?;
        let writer = HomeWriter::open(
            &home,
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )?;
        let ledger = Ledger::start(writer);
        std::fs::write(
            dir.path().join("floor"),
            format!(r#"{{"schema":1,"readerSchema":{QUOTA_ADMISSION}}}"#),
        )?;
        Ok(Self {
            dir,
            store,
            db,
            ledger,
        })
    }

    async fn import(&self, group: Group) -> Result<()> {
        group
            .import(
                &self.store,
                &self.ledger,
                &self.dir.path().join("home"),
                &self.dir.path().join("floor"),
                WRITES,
            )
            .await
    }

    async fn rows(&self, group: Group) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &self.store.backend else {
            bail!("SQLite")
        };
        let mut connection = db.pool.acquire().await?;
        group.read(&mut connection).await
    }

    async fn restart(&self, group: Group, home: bool, expected: &Rows) -> Result<()> {
        let reopened = Self::open(self.dir.path(), "main").await?;
        for _ in 0..2 {
            match group.locate(&reopened, &self.ledger).await? {
                Location::Home(rows) => {
                    assert!(home);
                    assert_eq!(&rows, expected);
                }
                Location::Main => {
                    assert!(!home);
                    assert_eq!(&self.rows(group).await?, expected);
                }
            }
            assert!(!reopened.reset_timers_may_run());
        }
        Ok(())
    }
}

#[tokio::test]
async fn each_crash_leaves_one_owner_and_no_new_reset() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        for (point, home) in [
            ("between the first marks", false),
            ("after the mark", false),
            ("before the ledger commit", false),
            ("after the ledger commit", true),
            ("before the end is noted", true),
            ("between the last marks", true),
            ("after the end is noted", true),
        ] {
            let start = Start::new().await?;
            let rows = start.rows(group).await?;
            let result = failing_at(point, start.import(group)).await;
            assert_eq!(
                result.is_ok(),
                point == "after the ledger commit",
                "{point}: {result:?}"
            );
            start.restart(group, home, &rows).await?;
        }
        for (point, home) in [
            ("before the main commit", true),
            ("after the main commit", true),
            ("before the ledger commit", true),
            ("after the ledger commit", false),
            ("before the end is noted", false),
            ("between the last marks", false),
            ("after the end is noted", false),
        ] {
            let start = Start::new().await?;
            let rows = start.rows(group).await?;
            start.import(group).await?;
            let result = failing_at(point, group.export(&start.store, &start.ledger)).await;
            assert_eq!(
                result.is_ok(),
                point == "after the ledger commit",
                "{point}: {result:?}"
            );
            start.restart(group, home, &rows).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn floor_fences_and_two_independent_round_trips() -> Result<()> {
    let start = Start::new().await?;
    let floor = start.dir.path().join("floor");
    let (store, ledger) = (&start.store, &start.ledger);
    assert!(
        Group::Resets
            .move_home(store, ledger, &start.dir.path().join("home"), &floor)
            .await
            .is_err()
    );
    assert!(
        Group::Resets
            .import(
                store,
                ledger,
                &start.dir.path().join("home"),
                &floor.with_extension("absent"),
                WRITES
            )
            .await
            .is_err()
    );
    let resets = start.rows(Group::Resets).await?;
    let policy = start.rows(Group::Admission).await?;
    for _ in 0..2 {
        start.import(Group::Resets).await?;
        assert_eq!(
            Group::Admission.locate(store, ledger).await?,
            Location::Main
        );
        start.import(Group::Admission).await?;
        for group in [Group::Resets, Group::Admission] {
            for (table, _) in group.definitions() {
                let count:i64 = start.db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND tbl_name=? AND name LIKE '%_moved_%'",[table],|r|r.get(0))?;
                assert_eq!(count, 3);
            }
        }
        assert!(store.claim_provider_reset("example", "lane").await.is_err());
        assert!(
            store
                .claim_account_reset_schedule("owner", "acct", "named")
                .await
                .is_err()
        );
        for sql in [
            "INSERT INTO scheduled_provider_actions SELECT * FROM scheduled_provider_actions",
            "UPDATE provider_account_reset_schedules SET next_attempt_at_ms=1",
            "DELETE FROM provider_action_logs",
            "UPDATE p10_admission_freezes SET state='open'",
            "DELETE FROM p10_management_profiles",
        ] {
            assert!(
                start
                    .db
                    .execute(sql, [])
                    .unwrap_err()
                    .to_string()
                    .contains("have moved")
            );
        }
        Group::Resets.export(store, ledger).await?;
        start.restart(Group::Admission, true, &policy).await?;
        Group::Admission.export(store, ledger).await?;
        assert_eq!(start.rows(Group::Resets).await?, resets);
        assert_eq!(start.rows(Group::Admission).await?, policy);
    }
    Ok(())
}

#[tokio::test]
async fn an_older_main_or_empty_ledger_never_authorizes_a_reset() -> Result<()> {
    let start = Start::new().await?;
    let group = Group::Resets;
    start.db.execute(
        "VACUUM INTO ?",
        [start.dir.path().join("old").to_str().unwrap()],
    )?;
    let old = Start::open(start.dir.path(), "old").await?;
    assert!(start.store.claim_provider_reset("example", "lane").await?);
    start.import(group).await?;
    assert!(group.locate(&old, &start.ledger).await.is_err());
    let empty = Start::new().await?;
    assert!(group.locate(&start.store, &empty.ledger).await.is_err());
    group.export(&start.store, &start.ledger).await?;
    assert!(group.locate(&old, &start.ledger).await.is_err());
    assert!(group.locate(&start.store, &empty.ledger).await.is_err());
    assert!(!start.store.claim_provider_reset("example", "lane").await?);
    for file in [DataFile::Main, DataFile::Ledger] {
        start.store.origins.forget(file);
        assert!(start.import(group).await.is_err());
        start.store.origins.suppose(file, Some(1));
        assert!(start.import(group).await.is_err());
        start.store.origins.suppose(file, None);
    }
    Ok(())
}

#[tokio::test]
async fn a_mark_in_transit_needs_its_own_prepared_generation() -> Result<()> {
    let start = Start::new().await?;
    let other = Start::new().await?;
    for db in [&start, &other] {
        let result = failing_at("before the end is noted", db.import(Group::Resets)).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "failed before the end is noted"
        );
        assert!(
            db.store
                .claim_provider_reset("example", "lane")
                .await
                .is_err()
        );
    }
    let group = Group::Resets;
    assert!(group.locate(&start.store, &other.ledger).await.is_err());
    start.db.execute(
        "VACUUM INTO ?",
        [start.dir.path().join("moving").to_str().unwrap()],
    )?;
    let stale = Start::open(start.dir.path(), "moving").await?;
    let reopened = Start::open(start.dir.path(), "main").await?;
    assert!(matches!(
        group.locate(&reopened, &start.ledger).await?,
        Location::Home(_)
    ));
    group.export(&reopened, &start.ledger).await?;
    assert!(group.locate(&stale, &start.ledger).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_changed_time_is_never_exported_without_its_integrity_record() -> Result<()> {
    let start = Start::new().await?;
    let group = Group::Resets;
    start.import(group).await?;
    assert!(
        group
            .return_main(&start.store, &start.ledger)
            .await
            .is_err()
    );
    start.ledger.core::<Resets,_>(WriteClass::Control,|tx| {
        tx.execute("UPDATE core_quota_actions_moved SET entries=json_set(entries,'$.scheduled_provider_actions[0].fire_at_ms',1)",[])?;
        Ok(())
    }).await?;
    assert!(group.locate(&start.store, &start.ledger).await.is_err());
    assert!(group.export(&start.store, &start.ledger).await.is_err());
    assert!(
        start
            .store
            .claim_provider_reset("example", "lane")
            .await
            .is_err()
    );
    Ok(())
}

const CHILD_DIR: &str = "MATRIX_TEST_QUOTA_DIR";

fn reopen_ledger(dir: &Path) -> Result<Ledger> {
    Ok(Ledger::start(HomeWriter::open(
        &dir.join("home"),
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?))
}

#[tokio::test]
#[ignore = "killed by the recovery test"]
async fn child() -> Result<()> {
    let Some(dir) = std::env::var_os(CHILD_DIR) else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    let store = Start::open(dir, "main").await?;
    let ledger = reopen_ledger(dir)?;
    let group = if std::env::var_os("MATRIX_TEST_QUOTA_RESETS").is_some() {
        Group::Resets
    } else {
        Group::Admission
    };
    if matches!(group.locate(&store, &ledger).await?, Location::Home(_)) {
        group.export(&store, &ledger).await
    } else {
        group
            .import(
                &store,
                &ledger,
                &dir.join("home"),
                &dir.join("floor"),
                WRITES,
            )
            .await
    }
}

async fn kill_and_recover(group: Group, back: bool, point: &str) -> Result<()> {
    use crate::store::preferences::faults::KILL_AT;
    use std::os::unix::process::ExitStatusExt as _;
    let (dir, rows) = {
        let start = Start::new().await?;
        let rows = start.rows(group).await?;
        if back {
            start.import(group).await?;
        }
        if point == "after the mark" {
            // Take a real older ledger with the same tables but a different
            // preparation. Neither that copy nor a foreign one can clear the mark.
            let failed = failing_at("after the mark", start.import(group)).await;
            assert_eq!(failed.unwrap_err().to_string(), "failed after the mark");
            let old = start.dir.path().join("old/home");
            std::fs::create_dir_all(&old)?;
            Connection::open(start.dir.path().join("home/home.sqlite3"))?.execute(
                "VACUUM INTO ?",
                [old.join("home.sqlite3").to_str().unwrap()],
            )?;
        }
        (start.dir, rows)
    };
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut command = std::process::Command::new(std::env::current_exe()?);
    if matches!(group, Group::Resets) {
        command.env("MATRIX_TEST_QUOTA_RESETS", "1");
    }
    let status = command
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(CHILD_DIR, dir.path())
        .env(KILL_AT, point)
        .status()?;
    assert_eq!(status.signal(), Some(9), "{group:?} {back} {point}");
    let start = Start {
        store: Start::open(dir.path(), "main").await?,
        db: Connection::open(dir.path().join("main"))?,
        ledger: reopen_ledger(dir.path())?,
        dir,
    };
    if point == "after the mark" {
        let older = reopen_ledger(&start.dir.path().join("old"))?;
        assert!(group.locate(&start.store, &older).await.is_err());
        let foreign = Start::new().await?;
        assert!(group.locate(&start.store, &foreign.ledger).await.is_err());
        if matches!(group, Group::Resets) {
            assert!(
                start
                    .store
                    .claim_provider_reset("example", "lane")
                    .await
                    .is_err()
            );
        }
    }
    let committed = matches!(
        point,
        "after the ledger commit"
            | "before the end is noted"
            | "between the last marks"
            | "after the end is noted"
    );
    let home = back != committed;
    start.restart(group, home, &rows).await?;
    if home {
        group.export(&start.store, &start.ledger).await?;
    }
    start.import(group).await?;
    group.export(&start.store, &start.ledger).await?;
    start.restart(group, false, &rows).await
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_transfers_can_move_again() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        for back in [false, true] {
            let mut points = if back {
                vec![
                    "after return witness",
                    "before the main commit",
                    "after the main commit",
                ]
            } else {
                vec![
                    "after fences",
                    "before pairing",
                    "before the mark",
                    "between the first marks",
                    "after the mark",
                ]
            };
            points.extend([
                "before the ledger commit",
                "inside the ledger commit",
                "after the ledger commit",
                "before the end is noted",
                "between the last marks",
                "after the end is noted",
            ]);
            for point in points {
                kill_and_recover(group, back, point)
                    .await
                    .with_context(|| format!("{group:?} back={back} {point}"))?;
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn recorded_restores_allow_only_the_reviewed_epochs() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        let start = Start::new().await?;
        let rows = start.rows(group).await?;
        let store = &start.store;
        let ledger = &start.ledger;
        store.origins.suppose(DataFile::Main, Some(7));
        assert!(group.locate(store, ledger).await.is_err());
        assert!(
            group
                .acknowledge_restore(store, Some(6), None)
                .await
                .is_err()
        );
        group.acknowledge_restore(store, Some(7), None).await?;
        assert_eq!(group.locate(store, ledger).await?, Location::Main);
        let reopened = Start::open(start.dir.path(), "main").await?;
        reopened.origins.suppose(DataFile::Main, Some(7));
        assert_eq!(group.locate(&reopened, ledger).await?, Location::Main);
        assert_eq!(start.rows(group).await?, rows);
        assert!(!store.reset_timers_may_run());
        let withdrawals: i64 = start.db.query_row(
            "SELECT count(*) FROM settings WHERE key='reset_schedules:restore'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(withdrawals, 0);
        start.import(group).await?;
        store.origins.suppose(DataFile::Ledger, Some(3));
        assert!(group.locate(store, ledger).await.is_err());
        assert!(group.export(store, ledger).await.is_err());
        group.acknowledge_restore(store, Some(7), Some(3)).await?;
        assert_eq!(
            group.locate(store, ledger).await?,
            Location::Home(rows.clone())
        );
        group.export(store, ledger).await?;
        assert_eq!(start.rows(group).await?, rows);
        store.origins.suppose(DataFile::Main, Some(8));
        assert!(group.locate(store, ledger).await.is_err());
        assert!(
            group
                .acknowledge_restore(store, Some(7), Some(3))
                .await
                .is_err()
        );
        store.origins.forget(DataFile::Ledger);
        assert!(
            group
                .acknowledge_restore(store, Some(8), None)
                .await
                .is_err()
        );
    }
    Ok(())
}

mod restored;

fn assert_fenced(db:&Connection,group:Group) {
    for &(table,keys) in group.definitions() {
        let column=keys[0];
        for statement in [
            format!("INSERT OR IGNORE INTO {table} SELECT * FROM {table} LIMIT 1"),
            format!("UPDATE {table} SET {column}={column}"),
            format!("DELETE FROM {table}"),
        ]{
            let result=db.execute(&statement,[]);
            assert!(result.as_ref().is_err_and(|err|err.to_string().contains("have moved to the Home ledger")), "{statement}: {result:?}");
        }
    }
}

#[tokio::test]
async fn every_write_is_fenced_before_each_transfer_and_while_moved()->Result<()>{
    for group in [Group::Resets,Group::Admission] {
        let start=Start::new().await?;
        let db=&start.db;
        let failed=failing_at("before the mark",start.import(group)).await;
        assert_eq!(failed.unwrap_err().to_string(),"failed before the mark");
        for (table,_) in group.definitions(){
            let count:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND tbl_name=? AND name LIKE '%_moved_%'",[table],|r|r.get(0))?;
            assert_eq!(count,3,"missing before the mark on {table}");
        }
        start.import(group).await?;
        assert_fenced(db,group);
        // A main copy prepared by a previous version can lack guards. The
        // return must install all of them before recording its first mark.
        for (table,_) in group.definitions(){
            for verb in ["insert","update","delete"]{
                db.execute(&format!("DROP TRIGGER {table}_moved_{verb}"),[])?;
            }
        }
        let failed=failing_at("after return witness",group.export(&start.store,&start.ledger)).await;
        assert_eq!(failed.unwrap_err().to_string(),"failed after return witness");
        assert_fenced(db,group);
        group.export(&start.store,&start.ledger).await?;
        let guarded=match group {
            Group::Resets=>Resets::GUARDED,
            Group::Admission=>Admission::GUARDED,
        };
        assert_eq!(guarded,group.definitions().iter().map(|(name,_)|*name).collect::<Vec<_>>());
    }
    Ok(())
}
