use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    machine_protocol::plugin_install::{InstallOutcome, InstallPhase, InstallUncertainty},
    plugin_operation::{
        Actor, fixture,
        installation::machine_fixture,
        resolution::{ResolutionIntent, ResolutionPermit},
    },
    store::{
        fixtures::session, plugin_installations::tests::machine_receipts as receipts,
        preferences::faults::KILL_AT,
    },
    telemetry_binding::writer::Change,
};

const WRITES: &[u32] = &[PLUGIN_JOURNALS];

struct Host {
    store: Store,
    ledger: Ledger,
    floor: PathBuf,
    db: Connection,
}

async fn connect(dir: &Path, name: &str) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join(name).display());
    Store::connect(&url, dir.join("artifacts")).await.unwrap()
}

impl Host {
    async fn open(dir: &Path) -> Self {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = connect(dir, "main.sqlite").await;
        store.migrate().await.unwrap();
        let writer = HomeWriter::open(
            &home,
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )
        .unwrap();
        let floor = dir.join("floor");
        std::fs::write(
            &floor,
            format!(r#"{{"schema":1,"readerSchema":{PLUGIN_JOURNALS}}}"#),
        )
        .unwrap();
        Self {
            store,
            ledger: Ledger::start(writer),
            floor,
            db: Connection::open(dir.join("main.sqlite")).unwrap(),
        }
    }

    async fn seed(&self) -> Journals {
        let store = &self.store;
        store.insert_session(&session("session-001")).await.unwrap();
        let install = machine_fixture("staged");
        receipts::installing(store, &install).await;
        let receipt = receipts::receipt(
            &install,
            InstallOutcome::Unknown {
                phase: InstallPhase::Staging,
                reason: InstallUncertainty::EffectFailure,
            },
        );
        let before = store
            .record_plugin_install_receipt(&install, &receipt)
            .await
            .unwrap();
        let permit = receipts::staging_resolution_permit(&before, install.machine_target.unwrap());
        store
            .resolve_plugin_install_staging(&permit, &before)
            .await
            .unwrap();

        let first = fixture("resolved");
        store.begin_plugin_uninstall(&first).await.unwrap();
        let before = store
            .recover_plugin_uninstalls(&first.service_id)
            .await
            .unwrap()
            .remove(0);
        let resolution = ResolutionIntent::new(
            "resolution-0000000000000001".into(),
            Actor::Admin {
                account: "operator".into(),
            },
            &before,
            chrono::Utc::now().timestamp_millis() + 120_000,
        )
        .unwrap();
        store
            .resolve_plugin_uninstall(&ResolutionPermit::for_test(resolution))
            .await
            .unwrap();
        let mut open = fixture("open");
        open.session_ids = (0..800).map(|i| format!("session-{i:03}")).collect();
        store.begin_plugin_uninstall(&open).await.unwrap();
        store
            .change_telemetry_binding(
                &Change::Begin(&telemetry_binding::fixture("binding")),
                &|| true,
            )
            .await
            .unwrap();
        read(store, &self.ledger).await.unwrap()
    }

    async fn there(&self) -> Result<()> {
        import(&self.store, &self.ledger, &self.floor, WRITES).await
    }

    async fn back(&self) -> Result<()> {
        export(&self.store, &self.ledger, WRITES).await
    }

    async fn check(&self, expected: &Journals, home: bool) {
        let found = read(&self.store, &self.ledger).await.unwrap();
        assert_eq!(&found, expected);
        assert_eq!(
            self.store.stay::<Tables>().await.unwrap().home().is_some(),
            home
        );
        for operation in found.installs.values() {
            assert!(
                self.store
                    .begin_plugin_install(&operation.intent)
                    .await
                    .is_err()
            );
        }
        for operation in found.uninstalls.values() {
            assert!(
                self.store
                    .begin_plugin_uninstall(&operation.intent)
                    .await
                    .is_err()
            );
        }
        assert_eq!(self.db.query_row("SELECT count(*) FROM sessions WHERE id='session-001' AND deleted_at_ms IS NULL",[],|row|row.get::<_,i64>(0)).unwrap(),1);
        for table in NAMES {
            let probe = self.db.unchecked_transaction().unwrap();
            let key = super::rows::key(table);
            let result = probe.execute(&format!("UPDATE {table} SET {key}={key}"), []);
            assert_eq!(result.is_err(), home, "{table}");
            if home {
                for change in [
                    format!("DELETE FROM {table}"),
                    format!("INSERT INTO {table} SELECT * FROM {table}"),
                ] {
                    let error = probe.execute(&change, []).unwrap_err();
                    assert!(
                        error.to_string().contains("plugin_journals have moved"),
                        "{change}: {error}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn all_five_round_trip_without_replaying_or_settling_an_open_operation() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    let before = host.seed().await;
    let bytes = Tables::read_main(&host.store)
        .await
        .unwrap()
        .digest()
        .unwrap();
    assert!(
        move_plugin_journals_to_home(&host.store, &host.ledger, &host.floor)
            .await
            .is_err()
    );
    assert!(host.store.mark(Tables::NAME).await.unwrap().is_none());
    std::fs::write(&host.floor, "{}").unwrap();
    assert!(host.there().await.is_err());
    drop(host);
    let host = Host::open(dir.path()).await;
    for _ in 0..2 {
        host.there().await.unwrap();
        host.there().await.unwrap();
        host.check(&before, true).await;
        assert!(return_to_main(&host.store, &host.ledger).await.is_err());
        let held = host
            .ledger
            .read(|db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM core_objects WHERE domain='plugin_journals'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            })
            .unwrap();
        assert_eq!(held, 1);
        host.back().await.unwrap();
        host.check(&before, false).await;
        assert_eq!(
            Tables::read_main(&host.store)
                .await
                .unwrap()
                .digest()
                .unwrap(),
            bytes
        );
    }
}

#[tokio::test]
async fn older_main_and_missing_home_are_never_empty_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    host.db
        .execute("VACUUM INTO ?", [dir.path().join("old").to_str().unwrap()])
        .unwrap();
    let old = connect(dir.path(), "old").await;
    host.there().await.unwrap();
    assert!(read(&old, &host.ledger).await.is_err());
    host.back().await.unwrap();
    assert!(read(&old, &host.ledger).await.is_err());
    host.seed().await;
    host.there().await.unwrap();
    let other = tempfile::tempdir().unwrap();
    let empty = Host::open(other.path()).await;
    assert!(read(&host.store, &empty.ledger).await.is_err());
    assert!(export(&old, &host.ledger, WRITES).await.is_err());
    host.ledger
        .core::<Tables, _>(WriteClass::Control, |tx| {
            tx.execute(
                "DELETE FROM core_plugin_journals_rows WHERE journal='plugin_install_operations'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(read(&host.store, &host.ledger).await.is_err());
    assert!(host.back().await.is_err());
}

const DIR: &str = "MATRIX_TEST_JOURNAL_DIR";

#[tokio::test]
#[ignore = "killed by the crash test"]
async fn child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let host = Host::open(Path::new(&dir)).await;
    if host.store.mark(Tables::NAME).await.unwrap().is_none() {
        host.there().await.unwrap();
    } else {
        host.back().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_at_each_step_then_reopen_both_files() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for back in [false, true] {
        let mut points = if back {
            vec!["before the main commit", "after the main commit"]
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
            let dir = tempfile::tempdir().unwrap();
            let host = Host::open(dir.path()).await;
            let expected = host.seed().await;
            if back {
                host.there().await.unwrap();
            }
            drop(host);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, dir.path())
                .env(KILL_AT, point)
                .status()
                .unwrap();
            assert_eq!(status.signal(), Some(9), "{point}");
            let host = Host::open(dir.path()).await;
            let committed = matches!(
                point,
                "after the ledger commit"
                    | "before the end is noted"
                    | "between the last marks"
                    | "after the end is noted"
            );
            host.check(&expected, back != committed).await;
            host.there().await.unwrap();
            host.back().await.unwrap();
            host.check(&expected, false).await;
        }
    }
}

// Register tests/restore_tests.rs with the shared ledger_place::Settle
// implementation. The offline move alone must continue to refuse mismatches.
